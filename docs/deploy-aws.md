# The API deployment

`api.chessmate.vickyapp.in` · account `098891714455` · region `ap-south-1` (Mumbai)

## The shape, and why

**One Graviton instance running everything in containers.** Not Fargate, not
RDS, not an ALB — and that is a decision rather than a shortcut.

The server keeps live games in memory (`game::hub`), so it cannot run as more
than one replica today. A load balancer in front of a single writable process,
and a managed database beside it, would cost roughly six times as much to buy
scalability the application cannot yet use. The moment the hub moves its state
into Valkey with pub/sub — which is already the plan — this compose file becomes
an ECS task definition and `DATABASE_URL` points at RDS. The server does not
change, because it never knew where it was running.

| | |
|---|---|
| Compute | `t4g.small` (2 vCPU Graviton, 2 GB), Amazon Linux 2023 |
| Storage | 20 GB gp3, encrypted |
| Address | Elastic IP `13.232.144.75` |
| TLS | Caddy, automatic Let's Encrypt |
| Registry | ECR `chessmate-server` |
| Secrets | SSM Parameter Store under `/chessmate/*` |
| Backups | nightly `pg_dump` to S3, 30 day expiry |

Roughly **$18/month**: instance ~$12.3, EBS ~$1.8, the public IPv4 address
~$3.6, ECR and S3 pennies. Fargate + RDS + ElastiCache + ALB would be $70-120.

## Things done deliberately

- **No SSH port.** The security group opens 80 and 443 only. Administration is
  through SSM Session Manager, so there is no open shell port and no key to
  lose.
- **Secrets are not in user-data.** User-data is readable by anything on the
  instance and visible in the console. They live in Parameter Store, and the
  instance role can read `/chessmate/*` and nothing else.
- **Caddy rather than an ALB.** It obtains and renews certificates itself and
  upgrades WebSockets without configuration. An ALB costs about as much as the
  instance and earns that only when there is more than one thing to balance.
- **IMDSv2 required**, root volume encrypted, S3 bucket private and encrypted.

## The one manual step

`vickyapp.in` is on GoDaddy nameservers, not Route 53, so the record has to be
added there:

    Type  A
    Name  api.chessmate
    Value 13.232.144.75
    TTL   600

Caddy retries continuously and will obtain a certificate within a minute of that
record resolving. Until then it logs `NXDOMAIN`, which is the expected state and
not a fault.

## Operating it

```sh
# A shell on the box, without SSH.
aws ssm start-session --target <instance-id> --region ap-south-1

# Ship a new version.
docker build -t chessmate-server:local .
docker tag chessmate-server:local 098891714455.dkr.ecr.ap-south-1.amazonaws.com/chessmate-server:latest
aws ecr get-login-password --region ap-south-1 | docker login --username AWS --password-stdin 098891714455.dkr.ecr.ap-south-1.amazonaws.com
docker push 098891714455.dkr.ecr.ap-south-1.amazonaws.com/chessmate-server:latest
# then on the instance:
docker compose -f /opt/chessmate/compose.yml pull && docker compose -f /opt/chessmate/compose.yml up -d
```

**A deploy ends every game in progress.** Live games are in the server's memory,
so replacing the container drops them. Until the hub's state moves to Valkey,
deploy when nobody is playing.

## Restoring a backup

```sh
aws s3 cp s3://chessmate-backups-098891714455/postgres/<file>.sql.gz .
gunzip -c <file>.sql.gz | docker exec -i chessmate-postgres-1 psql -U chessmate -d chessmate
```

## Not done yet

- **Credentials.** This was provisioned with a pasted SSO session. Ongoing
  deploys should use a role assumed by GitHub Actions through OIDC, so no
  long-lived key exists anywhere.
- **LiveKit.** `/chessmate/livekit-api-secret` holds `PLACEHOLDER_NOT_SET`.
  Voice tokens cannot be minted until it holds the real secret.
- **One availability zone, one instance.** Losing it means restoring from the
  nightly dump. Acceptable before launch, not after.

## Serving configuration from Remote Config

`CONFIG_SOURCE` decides where the served config document comes from. Unset it
is `database`, edited through `PUT /v1/app-config`. Set to `firebase` the
server reads the Remote Config template instead, so flags are changed in a
console with history and a rollback rather than a curl against this box.

Either way the *app* still reads one document from `GET /v1/app-config`. This
is only about where the server gets it, which is why it can be swapped without
touching a single install.

Two templates exist and they are not the same document. `firebase deploy
--only remoteconfig` writes the **client** one, which app SDKs fetch; the
server reads the **server** one, under the `firebase-server` namespace. Publish
to it with:

    python3 tool/publish_server_config.py infra/remoteconfig/remoteconfig.template.json

Getting this wrong is quiet in both directions — publish to the client template
and the server never sees the change, put a server flag there and it ships to
every install instead — so the tool exists rather than a documented curl.

### Turning it on

1. In the Google Cloud console for `chessmate-35e7d`, create a service account
   with the **Firebase Remote Config Viewer** role and download its JSON key.
2. Put the key on the host, readable only by root:

       sudo install -m 600 /dev/stdin /opt/chessmate/firebase-sa.json <<'EOF'
       ...the JSON...
       EOF

3. Add to `/opt/chessmate/.env`:

       CONFIG_SOURCE=firebase
       FIREBASE_SERVICE_ACCOUNT_HOST_PATH=/opt/chessmate/firebase-sa.json
       FIREBASE_SERVICE_ACCOUNT_FILE=/run/secrets/firebase-sa.json

   The file is mounted rather than passed as an environment variable: env is
   visible in `docker inspect` and in anything that captures the environment on
   a crash, and this is a private key.

4. `docker compose up -d server`, then check the boot log says
   `configuration from firebase`. If it says it fell back to the database, the
   service account was missing or unreadable — deliberately a warning and not a
   failure, because a config source that cannot be read must not stop the
   server starting.

### Watching for changes

Remote Config cannot push to a server — the real-time listener is a client SDK
feature and there is no webhook — so the server polls. `CONFIG_WATCH_SECONDS`
sets how often (30 by default), and an unchanged template answers 304 with no
body, which is what makes that affordable.

A publish shows up in the log as `configuration changed from=N to=M`. If you
edit the console and that line never appears, the server is not reading the
template you think it is.

### Going back to the database

Dump what Remote Config is serving into the row, then flip `CONFIG_SOURCE`:

    curl -sS https://api.chessmate.vickyapp.in/v1/app-config -o /tmp/cfg.json
    curl -sS -X PUT https://api.chessmate.vickyapp.in/v1/app-config \
      -H 'content-type: application/json' -H "x-admin-token: $ADMIN_TOKEN" \
      --data @/tmp/cfg.json

Do it in that order. Flipping first serves whatever the row last held, which
may be months stale.
