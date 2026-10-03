#!/bin/bash
# Runs ON the shared API host: fetch Carrom's secrets, log in to ECR, pull and start.
# Safe to re-run, and it is how every new version ships:
#   bash /opt/carrom/deploy.sh [image-tag]     (default: latest)
# A restart ends Carrom rooms and matches in progress (they live in memory);
# the other apps on the host are not touched.
set -euo pipefail
cd /opt/carrom
REGION=ap-south-1
ACCOUNT=$(aws sts get-caller-identity --query Account --output text)
REGISTRY=$ACCOUNT.dkr.ecr.$REGION.amazonaws.com

get() {
    aws ssm get-parameter --region "$REGION" --name "/carrom/$1" --with-decryption \
        --query Parameter.Value --output text
}

umask 077
{
    echo "IMAGE=$REGISTRY/carrom-server:${1:-latest}"
    echo "POSTGRES_PASSWORD=$(get postgres-password)"
    echo "JWT_SECRET=$(get jwt-secret)"
    echo "JWT_SECRET_CARROM=$(get jwt-secret-carrom)"
    echo "ADMIN_TOKEN=$(get admin-token)"
    # Optional until the web OAuth client exists.
    echo "CARROM_GOOGLE_CLIENT_IDS=$(get google-client-ids 2>/dev/null || true)"
} > .env.next
mv .env.next .env

aws ecr get-login-password --region "$REGION" \
    | docker login --username AWS --password-stdin "$REGISTRY" >/dev/null
docker compose pull server
docker compose up -d
