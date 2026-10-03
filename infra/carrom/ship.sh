#!/usr/bin/env bash
# Build the server image with carrom-core beside it, push it, and restart the
# Carrom host on it. Rooms and matches in progress end, so ship when it's quiet.
#
#   infra/carrom/ship.sh            build + push + deploy
#   infra/carrom/ship.sh build      build only (carrom-server:latest locally)
#
# Expects the carrom-guys checkout next to this repo (../carrom-guys), as the
# workspace Cargo.toml's path dependency does.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
carrom=$(cd "$repo/../carrom-guys" && pwd)
export AWS_DEFAULT_REGION=ap-south-1

ctx=$(mktemp -d)
trap 'rm -rf "$ctx"' EXIT
mkdir -p "$ctx/chessmate-platform" "$ctx/carrom-guys/unity/Assets/Carrom"
rsync -a --exclude target "$repo"/{Cargo.toml,Cargo.lock,rust-toolchain.toml,crates,conformance} "$ctx/chessmate-platform/"
rsync -a --exclude target "$carrom"/{core-rs,conformance,docs} "$ctx/carrom-guys/"
rsync -a "$carrom/unity/Assets/Carrom/Resources" "$ctx/carrom-guys/unity/Assets/Carrom/"
cp "$here/Dockerfile" "$ctx/Dockerfile"
tag=$(git -C "$repo" rev-parse --short HEAD)-$(git -C "$carrom" rev-parse --short HEAD)
docker build --platform linux/arm64 -t "carrom-server:$tag" -t carrom-server:latest "$ctx"
[ "${1:-}" = build ] && exit 0

account=$(aws sts get-caller-identity --query Account --output text)
registry=$account.dkr.ecr.ap-south-1.amazonaws.com
aws ecr get-login-password | docker login --username AWS --password-stdin "$registry" >/dev/null
docker tag "carrom-server:$tag" "$registry/carrom-server:$tag"
docker push -q "$registry/carrom-server:$tag"

instance=$(aws ec2 describe-instances --filters Name=tag:Name,Values=carrom-api Name=instance-state-name,Values=running \
    --query 'Reservations[0].Instances[0].InstanceId' --output text)
command=$(aws ssm send-command --instance-ids "$instance" --document-name AWS-RunShellScript \
    --parameters "commands=[\"bash /opt/carrom/deploy.sh $tag\"]" --query Command.CommandId --output text)
aws ssm wait command-executed --command-id "$command" --instance-id "$instance" || true
aws ssm get-command-invocation --command-id "$command" --instance-id "$instance" \
    --query '[Status,StandardErrorContent]' --output text
