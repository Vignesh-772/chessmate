#!/bin/bash
# Runs ON the shared API host: log in to ECR, pull a Carrom image and start it.
# Safe to re-run, and it is how every new version ships:
#   bash /opt/carrom/deploy.sh [image-tag]     (default: the tag already in .env)
# Secrets are in /opt/carrom/.env (root, 0600), kept like ChessMate's; the copy
# of record is the owner's private secrets repo.
# A restart ends Carrom rooms and matches in progress (they live in memory);
# the other apps on the host are not touched.
set -euo pipefail
cd /opt/carrom
[ -f .env ] || { echo "no /opt/carrom/.env" >&2; exit 1; }
REGION=ap-south-1
ACCOUNT=$(aws sts get-caller-identity --query Account --output text)
REGISTRY=$ACCOUNT.dkr.ecr.$REGION.amazonaws.com

if [ -n "${1:-}" ]; then
    sed -i "s#^IMAGE=.*#IMAGE=$REGISTRY/carrom-server:$1#" .env
fi

# compose.yml bind-mounts this file. A bind mount of a missing path makes
# Docker create a directory there, which then blocks the real file; an empty
# file instead reads as "no service account" and config comes from the
# database until the real one is put in place (then: docker compose up -d
# --force-recreate carrom).
[ -e firebase-sa.json ] || install -m 0444 /dev/null firebase-sa.json

aws ecr get-login-password --region "$REGION" \
    | docker login --username AWS --password-stdin "$REGISTRY" >/dev/null
docker compose pull carrom
docker compose up -d
