#!/usr/bin/env bash
# Run only on a disposable Linux runner in an empty network, mount and PID namespace.
set -euo pipefail
entry=$(realpath -e "$1"); archive=$(realpath -e "$2"); evidence=$3
[[ $(id -u) == 0 && $$ == 1 && -x $entry && ! -e $evidence ]]
# An unavailable engine or route table must not be reported as an empty one.
require_empty() {
  local rows
  rows=$("$@") || return 1
  [[ -z $rows ]]
}
ip -j link | jq -e 'map(.ifname) == ["lo"]' >/dev/null
ip link set lo up
require_empty ip -4 route show default
require_empty ip -6 route show default
tmp=$(mktemp -d /var/tmp/gh-offline-engine.XXXXXXXX)
daemon=''
diagnose_api() {
  # This is the empty engine started below. Do not print container environment,
  # raw health output or logs: the installed client uses a private bearer token.
  local api_id pid
  api_id=$(timeout 5 docker ps -aq --no-trunc \
    --filter label=com.docker.compose.project=goldenhoop-managed --filter label=com.docker.compose.service=api) || return 0
  [[ $api_id =~ ^[0-9a-f]{64}$ ]] || return 0
  timeout 5 docker inspect --format '{{json .State}}' "$api_id" | jq -c '{
    status:.Status, exit_code:.ExitCode, oom:.OOMKilled, health:.Health.Status,
    health_exits:[.Health.Log[]?.ExitCode]}' >&2
  pid=$(timeout 5 docker inspect --format '{{.State.Pid}}' "$api_id")
  if [[ $pid =~ ^[1-9][0-9]*$ && -e /proc/$pid/ns/net ]]; then
    if [[ /proc/$pid/ns/net -ef /proc/self/ns/net ]]; then echo 'api_netns=fixture'; else echo 'api_netns=different'; fi >&2
  fi
  curl --noproxy '*' --silent --max-time 2 --output /dev/null --write-out 'loopback_health_http=%{http_code}\n' \
    http://127.0.0.1:18080/healthz >&2 || :
  # Return only known error categories, even if the service logs arbitrary text.
  { timeout 5 docker logs --tail 24 "$api_id" 2>&1
    timeout 5 docker inspect --format '{{json .State.Health}}' "$api_id" 2>/dev/null
  } | jq -Rsc 'ascii_downcase as $log | {error_signals:(
    ["permission denied","operation not permitted","unable to open database","read-only",
     "no space left","address already in use","connection refused","transport error",
     "oci runtime exec failed","runc-process","no such file or directory","resource temporarily unavailable",
     "unauthorized"] | map(select(. as $s | $log | contains($s))))}' >&2
}
cleanup() {
  if (( $? != 0 )) && [[ -n $daemon ]] && kill -0 "$daemon" 2>/dev/null; then diagnose_api || :; fi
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
# The empty /run hides the login session's runtime directory. containerd's
# runc shim creates its exec spec there, including for Compose health checks.
install -d -m 0700 /run/gh-offline-runtime
XDG_RUNTIME_DIR=/run/gh-offline-runtime dockerd --config-file "$tmp/daemon.json" --exec-opt native.cgroupdriver=cgroupfs --bridge=none \
  --iptables=false --ip6tables=false --ip-masq=false --ip-forward=false --userland-proxy=false \
  --add-runtime "runsc=$(command -v runsc)" >"$tmp/daemon.log" 2>&1 &
daemon=$!
for _ in {1..120}; do docker info >/dev/null 2>&1 && break; kill -0 "$daemon" || { cat "$tmp/daemon.log"; exit 1; }; sleep 1; done
docker info --format '{{json .Runtimes}}' | jq -e 'has("runsc")' >/dev/null
require_empty docker image ls -aq
require_empty docker ps -aq
cd "$tmp/empty"
printf '%s\n' 4 "$archive" 2 YES 0 | bash "$entry"
cd /var/lib/goldenhoop-installer/docker
compose() { docker compose -p goldenhoop-managed --env-file .env -f compose.yaml "$@"; }
api() { compose exec -T api goldenhoop "$@"; }
# Both services use host networking: here "host" must be this route-less
# namespace, even if the runner already has a system Docker daemon.
for role in api worker; do
  id=$(compose ps -q "$role"); [[ $id =~ ^[0-9a-f]{64}$ ]]
  pid=$(docker inspect --format '{{.State.Pid}}' "$id")
  [[ $pid =~ ^[1-9][0-9]*$ && /proc/$pid/ns/net -ef /proc/self/ns/net ]]
done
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
require_empty docker ps -aq --filter "label=dev.goldenhoop.sandbox=$sid"
compose down --volumes
require_empty docker ps -aq
require_empty docker volume ls -q --filter label=com.docker.compose.project=goldenhoop-managed
require_empty ip -4 route show default
require_empty ip -6 route show default
sha=$(sha256sum "$archive"); sha=${sha%% *}
jq -n --arg sha "$sha" '{network:"loopback-only", initial_images:0, engine:"isolated", runtime:"runsc",
  command:"goldenhoop-offline-ok", cleanup:"complete", archive_sha256:$sha}' > "$evidence"
chmod 0644 "$evidence"
