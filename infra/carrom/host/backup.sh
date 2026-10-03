#!/bin/bash
# Nightly: the carrom database to S3 (the bucket expires dumps after 30 days).
set -euo pipefail
cd /opt/carrom
ACCOUNT=$(aws sts get-caller-identity --query Account --output text)
docker compose exec -T postgres pg_dump -U carrom carrom \
    | gzip \
    | aws s3 cp - "s3://carrom-backups-$ACCOUNT/postgres/carrom-$(date -u +%Y-%m-%dT%H%M).sql.gz"
