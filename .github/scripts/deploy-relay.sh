#!/usr/bin/env bash
# Runs on EC2 via SSH. Never builds code or changes .env/Caddy/coturn.
set -euo pipefail

deploy_path=${1:?Expected Compose project directory}
commit=${2:?Expected tested commit SHA}
health_url=${3:?Expected public HTTPS health endpoint}
staging=${4:?Expected uploaded image directory}

[[ "$commit" =~ ^[0-9a-f]{40}$ ]] || { echo 'Invalid commit SHA' >&2; exit 1; }
[[ "$deploy_path" == /* && -f "$deploy_path/docker-compose.yml" && -f "$deploy_path/.env" ]] || {
  echo 'An existing Compose project and .env are required; bootstrap the server first.' >&2
  exit 1
}
[[ "$health_url" == https://* && "$staging" =~ ^/var/tmp/plenum-deploy\.[a-zA-Z0-9]+$ ]] || exit 1

cleanup() {
  rm -f "$staging/relay-image.tar.gz" "$staging/relay-image.tar.gz.sha256" "$staging/image.yml"
  rmdir "$staging"
}
trap cleanup EXIT

base=(docker compose --project-directory "$deploy_path" -f "$deploy_path/docker-compose.yml")
"${base[@]}" config --quiet
previous_container=$("${base[@]}" ps -q relay-server)
[[ -n "$previous_container" ]] || { echo 'Refusing deployment without an existing running relay to roll back to.' >&2; exit 1; }
previous_image=$(docker inspect --format '{{.Image}}' "$previous_container")
[[ "$(curl --fail --silent --show-error --max-time 10 "$health_url")" == OK ]] || {
  echo 'Existing public relay health check failed; refusing to replace it.' >&2
  exit 1
}

cd "$staging"
sha256sum --check relay-image.tar.gz.sha256
gzip -dc relay-image.tar.gz | docker load
image="plenum-relay:$commit"
image_arch=$(docker image inspect --format '{{.Architecture}}' "$image")
server_arch=$(docker info --format '{{.Architecture}}')
case "$server_arch" in
  x86_64) server_arch=amd64 ;;
  aarch64) server_arch=arm64 ;;
esac
[[ "$image_arch" == "$server_arch" ]] || { echo "Image architecture $image_arch does not match EC2 $server_arch" >&2; exit 1; }
rollback_image="plenum-relay:rollback-$commit"
docker tag "$previous_image" "$rollback_image"

activate() {
  printf 'services:\n  relay-server:\n    image: "%s"\n' "$1" > "$staging/image.yml"
  # The original Compose build definition remains, but this explicitly forbids builds/pulls.
  "${base[@]}" -f "$staging/image.yml" up -d --no-deps --no-build --pull never relay-server || return 1
  local container status
  for attempt in {1..30}; do
    container=$("${base[@]}" ps -q relay-server) || return 1
    if [[ -n "$container" ]]; then
      status=$(docker inspect --format '{{if .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}' "$container") || return 1
      # Legacy rollback images may not have a Docker HEALTHCHECK.
      if [[ "$status" == healthy || "$status" == running ]]; then
        if [[ "$(curl --fail --silent --max-time 5 "$health_url")" == OK ]]; then
          return 0
        fi
      fi
    fi
    sleep 2
  done
  return 1
}

if activate "$image"; then
  echo "Successfully deployed tested commit $commit."
else
  echo 'Relay activation/smoke test failed; restoring the previous image.' >&2
  docker logs --tail 80 "$("${base[@]}" ps -aq relay-server)" >&2 || true
  if activate "$rollback_image"; then
    echo 'Previous relay image restored and healthy.' >&2
  else
    echo 'CRITICAL: rollback failed. Inspect the EC2 relay immediately.' >&2
  fi
  exit 1
fi
