#!/bin/bash
# EC2 user-data for the Carrom host. provision.sh appends the files it installs
# (compose.yml, Caddyfile, deploy.sh, backup.sh) as heredocs before the last
# line. No secrets in here: user-data is readable from the instance and the
# console; the instance role reads /carrom/* from Parameter Store instead.
set -euxo pipefail

dnf install -y docker
systemctl enable --now docker
mkdir -p /usr/local/lib/docker/cli-plugins
curl -fsSL https://github.com/docker/compose/releases/download/v2.29.7/docker-compose-linux-aarch64 \
    -o /usr/local/lib/docker/cli-plugins/docker-compose
chmod +x /usr/local/lib/docker/cli-plugins/docker-compose

# A little swap so a pg_dump during a busy minute cannot OOM the server.
if [ ! -f /swapfile ]; then
    dd if=/dev/zero of=/swapfile bs=1M count=1024
    chmod 600 /swapfile && mkswap /swapfile && swapon /swapfile
    echo '/swapfile none swap defaults 0 0' >> /etc/fstab
fi

mkdir -p /opt/carrom
cd /opt/carrom
#__FILES__

chmod +x deploy.sh backup.sh

cat > /etc/systemd/system/carrom-backup.service <<'UNIT'
[Unit]
Description=Back up the carrom database to S3
[Service]
Type=oneshot
ExecStart=/opt/carrom/backup.sh
UNIT
cat > /etc/systemd/system/carrom-backup.timer <<'UNIT'
[Unit]
Description=Nightly carrom database backup
[Timer]
OnCalendar=*-*-* 21:30:00
Persistent=true
[Install]
WantedBy=timers.target
UNIT
systemctl daemon-reload
systemctl enable --now carrom-backup.timer

bash /opt/carrom/deploy.sh
