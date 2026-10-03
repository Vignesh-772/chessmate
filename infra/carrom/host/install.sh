#!/bin/bash
# Runs ON the shared API host, once: installs Carrom beside ChessMate.
# Expects compose.yml, Caddyfile.block, deploy.sh, backup.sh and .env in
# /opt/carrom (ship.sh install puts the files there; .env comes from the
# owner's secrets repo). Safe to re-run.
#
# The only thing it changes outside /opt/carrom is ChessMate's Caddyfile, and
# only by appending the api.vickyapp.in block: validated before Caddy reloads
# (a graceful reload; chess connections are not dropped), and put back as it
# was if validation fails.
set -euo pipefail
cd /opt/carrom
chmod +x deploy.sh backup.sh
chmod 600 .env

bash deploy.sh

caddyfile=/opt/chessmate/Caddyfile
if ! grep -q '^api.vickyapp.in' "$caddyfile"; then
    cp -p "$caddyfile" "$caddyfile.before-carrom"
    # Append in place: the file is bind-mounted into the container, and a
    # rename (sed -i, mv) would leave Caddy looking at the old inode.
    cat Caddyfile.block >> "$caddyfile"
    if ! docker exec chessmate-caddy-1 caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile; then
        cat "$caddyfile.before-carrom" > "$caddyfile"
        echo "Caddyfile did not validate; restored it unchanged" >&2
        exit 1
    fi
    docker exec chessmate-caddy-1 caddy reload --config /etc/caddy/Caddyfile --adapter caddyfile
fi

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
OnCalendar=*-*-* 21:45:00
Persistent=true
[Install]
WantedBy=timers.target
UNIT
systemctl daemon-reload
systemctl enable --now carrom-backup.timer
echo "carrom installed"
