#!/usr/bin/env bash
# Carrom on the shared API host (the chessmate-api instance), over SSM.
#
#   infra/carrom/ship.sh build      build carrom-server:latest locally
#   infra/carrom/ship.sh install ENV  first time: copy the kit and the .env file ENV
#                                     (from the secrets repo) to /opt/carrom, run host/install.sh
#   infra/carrom/ship.sh            build, push, and restart Carrom on the new image
#
# Restarting ends Carrom rooms and matches in progress (they live in memory);
# ChessMate and Trace & Write are not restarted. Expects the carrom-guys
# checkout next to this repo, as the workspace's path dependency does.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
export AWS_DEFAULT_REGION=ap-south-1

instance() {
    aws ec2 describe-instances --filters Name=tag:Name,Values=chessmate-api Name=instance-state-name,Values=running \
        --query 'Reservations[0].Instances[0].InstanceId' --output text
}

# Runs commands on the host and prints their output; fails if they fail.
on_host() {
    local id command status
    id=$(instance)
    command=$(aws ssm send-command --instance-ids "$id" --document-name AWS-RunShellScript \
        --comment "carrom: $1" --parameters "$(jq -n --arg c "$2" '{commands: [$c]}')" \
        --query Command.CommandId --output text)
    aws ssm wait command-executed --command-id "$command" --instance-id "$id" 2>/dev/null || true
    aws ssm get-command-invocation --command-id "$command" --instance-id "$id" \
        --query '[StandardOutputContent,StandardErrorContent]' --output text
    status=$(aws ssm get-command-invocation --command-id "$command" --instance-id "$id" --query Status --output text)
    [ "$status" = Success ] || { echo "carrom: $1 -> $status" >&2; return 1; }
}

build() {
    local carrom ctx
    carrom=$(cd "$repo/../carrom-guys" && pwd)
    ctx=$(mktemp -d)
    mkdir -p "$ctx/chessmate-platform" "$ctx/carrom-guys/unity/Assets/Carrom"
    rsync -a --exclude target "$repo"/{Cargo.toml,Cargo.lock,rust-toolchain.toml,crates,conformance} "$ctx/chessmate-platform/"
    rsync -a --exclude target "$carrom"/{core-rs,core-rs-v1,conformance,docs} "$ctx/carrom-guys/"
    rsync -a "$carrom/unity/Assets/Carrom/Resources" "$ctx/carrom-guys/unity/Assets/Carrom/"
    cp "$here/Dockerfile" "$ctx/Dockerfile"
    tag=$(git -C "$repo" rev-parse --short HEAD)-$(git -C "$carrom" rev-parse --short HEAD)
    docker build --platform linux/arm64 -t "carrom-server:$tag" -t carrom-server:latest "$ctx"
    rm -rf "$ctx"
}

case "${1:-}" in
build)
    build
    ;;
install)
    env_file=${2:?usage: ship.sh install path/to/carrom.env}
    script="mkdir -p /opt/carrom && cd /opt/carrom && umask 077"
    script+=" && echo $(base64 < "$env_file" | tr -d '\n') | base64 -d > .env"
    for f in compose.yml Caddyfile.block host/deploy.sh host/backup.sh host/install.sh; do
        script+=" && echo $(base64 < "$here/$f" | tr -d '\n') | base64 -d > $(basename "$f")"
    done
    on_host install "$script && bash install.sh"
    ;;
"")
    build
    account=$(aws sts get-caller-identity --query Account --output text)
    registry=$account.dkr.ecr.ap-south-1.amazonaws.com
    aws ecr get-login-password | docker login --username AWS --password-stdin "$registry" >/dev/null
    docker tag "carrom-server:$tag" "$registry/carrom-server:$tag"
    docker tag "carrom-server:$tag" "$registry/carrom-server:latest"
    docker push -q "$registry/carrom-server:$tag"
    docker push -q "$registry/carrom-server:latest"
    on_host "deploy $tag" "bash /opt/carrom/deploy.sh $tag"
    ;;
*)
    sed -n '2,10p' "$0"
    exit 2
    ;;
esac
