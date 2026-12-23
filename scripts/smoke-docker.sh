#!/bin/bash
# Test an image: read-only root, start, pages, deploy, restart, stop.
#
#     scripts/smoke-docker.sh IMAGE [PORT]
set -euo pipefail
image=$1 port=${2:-21890}
name=pnex-flow-smoke-$$ url=http://127.0.0.1:$port
trap 'docker rm -f "$name" >/dev/null 2>&1; docker volume rm "$name" >/dev/null 2>&1' EXIT
trap 'echo "failed at line $LINENO"; docker logs "$name" 2>&1 | tail -30' ERR

healthy() {
  for _ in $(seq 60); do
    [ "$(docker inspect -f '{{.State.Health.Status}}' "$name")" = healthy ] && return
    sleep 0.5
  done
  return 1
}

docker run -d --name "$name" --read-only --tmpfs /tmp --cap-drop ALL --security-opt no-new-privileges \
  -p "127.0.0.1:$port:1888" -v "$name:/data" "$image" >/dev/null
healthy
echo "ok: healthy, with a read-only root and no capability"
[ "$(docker exec "$name" id -u)" = 1000 ]
echo "ok: not root"
curl -fsS "$url/api/health" | grep -q healthy
curl -fsS "$url/app/" | grep -qi '<html'
curl -fsS "$url/?editor" | grep -qi '<html'
docker exec "$name" ls /opt/pnex-flow/LICENSE /opt/pnex-flow/NOTICE /opt/pnex-flow/shared/connectors/spotify.json >/dev/null
echo "ok: App, editor, Catalog and licences"
curl -fsS -X POST "$url/flows" -H 'Content-Type: application/json' -H 'Node-RED-Deployment-Type: full' \
  -d '[{"id":"5a0ce0000000f100","type":"tab","label":"smoke"}]'
docker restart "$name" >/dev/null
healthy
curl -fsS "$url/flows" | grep -q '"smoke"'
echo "ok: the flows stay after a restart"
start=$(date +%s%N)
docker stop -t 20 "$name" >/dev/null
echo "ok: stops in $((($(date +%s%N) - start) / 1000000)) ms"
[ "$(docker inspect -f '{{.State.ExitCode}}' "$name")" = 0 ]
docker image inspect -f 'size: {{.Size}} bytes' "$image"
