#!/usr/bin/env bash
# Run only on a disposable Linux runner in an empty network, mount and PID namespace.
set -euo pipefail
entry=$(realpath -e "$1"); archive=$(realpath -e "$2"); evidence=$3
[[ $(id -u) == 0 && $$ == 1 && -x $entry && ! -e $evidence ]]
ip -j link | jq -e 'map(.ifname) == ["lo"]' >/dev/null
ip link set lo up
[[ -z $(ip -4 route show default) && -z $(ip -6 route show default) ]]
tmp=$(mktemp -d /var/tmp/gh-offline-engine.XXXXXXXX)
daemon=''
cleanup() {
  if [[ -n $daemon ]]; then kill -TERM "$daemon" 2>/dev/null || :; wait "$daemon" || :; fi
  cd /
  for path in /var/lib /run; do
    if [[ "$tmp/${path##*/}" -ef $path ]]; then umount -R -- "$path"; fi
  done
  [[ $tmp == /var/tmp/gh-offline-engine.???????? && ! -L $tmp ]]
  rm -rf --one-file-system -- "$tmp"
}
trap cleanup EXIT
mkdir "$tmp"/{lib,run,empty}
mount --bind "$tmp/lib" /var/lib
mount --bind "$tmp/run" /run
export HOME="$tmp/empty" DOCKER_HOST=unix:///var/run/docker.sock
unset DOCKER_CONTEXT DOCKER_CONFIG DOCKER_TLS_VERIFY HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy
printf '{}\n' > "$tmp/daemon.json"
dockerd --config-file "$tmp/daemon.json" --exec-opt native.cgroupdriver=cgroupfs --bridge=none \
  --iptables=false --ip6tables=false --ip-masq=false --ip-forward=false --userland-proxy=false \
  --add-runtime "runsc=$(command -v runsc)" >"$tmp/daemon.log" 2>&1 &
daemon=$!
for _ in {1..120}; do docker info >/dev/null 2>&1 && break; kill -0 "$daemon" || { cat "$tmp/daemon.log"; exit 1; }; sleep 1; done
docker info --format '{{json .Runtimes}}' | jq -e 'has("runsc")' >/dev/null
[[ -z $(docker image ls -aq) && -z $(docker ps -aq) ]]
cd "$tmp/empty"
printf '%s\n' 4 "$archive" 2 YES 0 | bash "$entry"
cd /var/lib/goldenhoop-installer/docker
compose() { docker compose -p goldenhoop-managed --env-file .env -f compose.yaml "$@"; }
api() { compose exec -T api goldenhoop "$@"; }
for _ in {1..90}; do
  if api profiles | jq -e 'any(.[]; .id == "local-gvisor" and .availability == "available")' >/dev/null; then break; fi
  sleep 1
done
mapfile -t agents < <(docker image ls 'goldenhoop-host-install-agent:*' --format '{{.Repository}}:{{.Tag}}')
[[ ${#agents[@]} == 1 ]]
sid=$(api create --profile local-gvisor --image "${agents[0]}" --ttl 300 | jq -er '.sandbox.id')
[[ $sid =~ ^[0-9a-f-]{36}$ ]]
mapfile -t providers < <(docker ps -q --filter "label=dev.goldenhoop.sandbox=$sid" --filter label=dev.goldenhoop.role=sandbox)
[[ ${#providers[@]} == 1 && $(docker inspect -f '{{.HostConfig.Runtime}}' "${providers[0]}") == runsc ]]
[[ $(api exec "$sid" -- /bin/echo goldenhoop-offline-ok) == goldenhoop-offline-ok ]]
api delete "$sid"
api get "$sid" | jq -e '.state == "terminated" and .cleanup == "complete"' >/dev/null
[[ -z $(docker ps -aq --filter "label=dev.goldenhoop.sandbox=$sid") ]]
compose down --volumes
[[ -z $(docker ps -aq) ]]
sha=$(sha256sum "$archive"); sha=${sha%% *}
jq -n --arg sha "$sha" '{network:"loopback-only", initial_images:0, engine:"isolated", runtime:"runsc",
  command:"goldenhoop-offline-ok", cleanup:"complete", archive_sha256:$sha}' > "$evidence"
chmod 0644 "$evidence"
