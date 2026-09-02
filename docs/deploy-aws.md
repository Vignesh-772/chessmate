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

## Where configuration comes from

Two documents, and the app decides which it reads.

**The app reads Remote Config directly**, and that is the normal path. The
client SDK holds a connection open, so a publish reaches every running app in
seconds and a closed one picks it up on its next launch. Nothing polls.

**The server serves `GET /v1/app-config`** from its database row, edited with
`PUT /v1/app-config`. That is the other path, and the app fetches it once at
open — not on a timer.

`config_source` in Remote Config chooses: `remote` or `server`. It lives there
rather than on the server because moving traffic off a server that is having a
bad day must not require asking that server. An unrecognised value falls back
to what the build was compiled with, so a typo in the console cannot decide it.

Publish the app-facing template with:

    python3 tool/publish_server_config.py infra/remoteconfig/remoteconfig.template.json

which writes the **server** namespace, and the same file through
`firebase deploy --only remoteconfig` from `infra/remoteconfig/`, which writes
the **client** namespace the app actually reads. They are separate documents
that share a console, and getting them out of step is quiet in both directions.

### The server can read Remote Config too, and does not

`CONFIG_SOURCE=firebase` with `FIREBASE_SERVICE_ACCOUNT_FILE` makes the server
read the `firebase-server` template instead of its database row. The code,
the service account (`chessmate-config@`, read-only) and the template all
exist and work.

It is not switched on, deliberately. A server has no realtime option — the
Remote Config realtime endpoint authenticates as an app *installation*, which
a backend does not have — so a server reading Remote Config can only poll, and
polling was the thing worth getting rid of. The route is kept because the day
the app has to stop talking to Remote Config directly, this is how the server
carries the same values.

It fails safe either way: with no usable service account the server says so on
boot and falls back to the database rather than refusing to start.

### Going back to the database entirely

Dump what Remote Config serves into the row, then point `config_source` at
`server`:

    curl -sS https://api.chessmate.vickyapp.in/v1/app-config -o /tmp/cfg.json
    curl -sS -X PUT https://api.chessmate.vickyapp.in/v1/app-config \
      -H 'content-type: application/json' -H "x-admin-token: $ADMIN_TOKEN" \
      --data @/tmp/cfg.json

In that order. Switching first serves whatever the row last held, which may be
months stale.
