#!/bin/bash
# Nightly: the carrom database to S3, beside ChessMate's dumps in the bucket the
# host can already write to (and which expires dumps after 30 days). No bucket
# or permission of Carrom's own, so nothing new on the bill.
set -euo pipefail
cd /opt/carrom
ACCOUNT=$(aws sts get-caller-identity --query Account --output text)
docker compose exec -T postgres pg_dump -U carrom carrom \
    | gzip \
    | aws s3 cp - "s3://chessmate-backups-$ACCOUNT/postgres/carrom-$(date -u +%Y-%m-%dT%H%M).sql.gz"
