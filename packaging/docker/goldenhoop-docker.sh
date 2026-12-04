#!/usr/bin/env bash
# Install the two trusted services from a tagged release into the current directory.
set -euo pipefail

die() { printf '%s\n' "$*" >&2; exit 1; }
sha_id() { [[ $1 =~ ^sha256:[0-9a-f]{64}$ ]]; }

# Older Docker engines address images by their config hash. The containerd
# store may address the same linux/amd64 image by a manifest digest instead.
# Verify the config bytes of that immutable local image before using its ID.
resolve_agent() (
  local ref=$1 expected=$2 id tmp member actual
  sha_id "$expected" || die "Invalid accepted agent config digest"
  id=$(docker image inspect --format '{{.Id}}' "$ref")
  sha_id "$id" || die "Invalid local image ID: $ref"
  [[ $(docker image inspect --format '{{.Os}}/{{.Architecture}}' "$id") == linux/amd64 ]] ||
    die "Expected a linux/amd64 agent"
  if [[ $id != "$expected" ]]; then
    tmp=$(mktemp -d)
    trap 'rm -f -- "$tmp/image.tar"; rmdir -- "$tmp"' EXIT
    docker image save --platform linux/amd64 -o "$tmp/image.tar" "$id"
    member=$(tar -xOf "$tmp/image.tar" manifest.json |
      jq -er 'if length == 1 then .[0].Config else error("expected one platform image") end')
    [[ $member =~ ^(blobs/sha256/[0-9a-f]{64}|[0-9a-f]{64}\.json)$ ]] ||
      die "Invalid config member in Docker archive"
    actual=$(tar -xOf "$tmp/image.tar" "$member" | sha256sum)
    [[ ${actual%% *} == "${expected#sha256:}" ]] || die "Agent config differs from the release"
  fi
  printf '%s\n' "$id"
)

install_server() (
  local tag=$1 allow=0 repo=hlmark0/goldenhoop tmp server agent expected config_sum actual agent_id gid token
  [[ $tag =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(alpha|beta|rc)\.[1-9][0-9]*)?$ ]] ||
    die "Use the exact release tag, including v"
  case ${2:-} in --trusted-local) allow=1;; '') ;; *) die "Unknown option: $2";; esac
  local socket_info endpoint=${DOCKER_HOST:-}
  if [[ -n ${DOCKER_CONTEXT:-} || -z $endpoint ]]; then
    endpoint=$(docker context inspect --format '{{.Endpoints.docker.Host}}' "$(docker context show)")
  fi
  [[ $endpoint == unix:///var/run/docker.sock ||
     ( $endpoint == unix:///* && ${endpoint#unix://} -ef /var/run/docker.sock ) ]] ||
    die "Select the local Linux Docker Engine at /var/run/docker.sock"
  socket_info=$(LC_ALL=C stat -Lc '%F:%g' /var/run/docker.sock 2>/dev/null) ||
    die "A local Linux Docker Engine socket is required"
  [[ $socket_info =~ ^socket:([0-9]+)$ ]] || die "A local Linux Docker Engine socket is required"
  gid=${BASH_REMATCH[1]}
  [[ ! -e .env && ! -L .env && ! -e compose.yaml && ! -L compose.yaml ]] ||
    die "Use a new installation directory, or restart the existing one with docker compose up -d"
  local existing_containers existing_volumes
  existing_containers=$(docker ps -aq --filter label=com.docker.compose.project=goldenhoop)
  existing_volumes=$(docker volume ls -q --filter label=com.docker.compose.project=goldenhoop)
  [[ -z $existing_containers && -z $existing_volumes ]] ||
    die "A goldenhoop Compose project already exists. Use its original installation directory."
  docker compose version >/dev/null
  umask 077
  tmp=$(mktemp -d ./.goldenhoop-install.XXXXXXXX)
  trap 'rm -f -- "$tmp/compose.yaml" "$tmp/env"; rmdir -- "$tmp"' EXIT
  curl -fsSL --retry 3 --proto '=https' \
    "https://github.com/mark0-cn/GoldenHoop/releases/download/$tag/goldenhoop-compose.yaml" -o "$tmp/compose.yaml"
  server="$repo:server-$tag"
  agent="$repo:$tag"
  docker pull --platform linux/amd64 "$server"
  local server_id
  server_id=$(docker image inspect --format '{{.Id}}' "$server")
  sha_id "$server_id" || die "Invalid local server image ID"
  [[ $(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.version"}}' "$server_id") == "${tag#v}" ]] ||
    die "Server version differs from the selected release"
  config_sum=$(docker image inspect --format '{{index .Config.Labels "dev.goldenhoop.compose-sha256"}}' "$server_id")
  actual=$(sha256sum "$tmp/compose.yaml")
  [[ ${actual%% *} == "$config_sum" ]] || die "Compose file differs from the verified service image"
  expected=$(docker image inspect --format '{{index .Config.Labels "dev.goldenhoop.agent-config-id"}}' "$server_id")
  docker pull --platform linux/amd64 "$agent"
  agent_id=$(resolve_agent "$agent" "$expected")
  docker pull --platform linux/amd64 debian:bookworm-slim
  token=$(openssl rand -hex 32)
  printf '%s\n' "GOLDENHOOP_VERSION=$tag" "GOLDENHOOP_SERVER_IMAGE=$server_id" \
    "GOLDENHOOP_AGENT_LOCAL_ID=$agent_id" "GOLDENHOOP_DOCKER_GID=$gid" \
    "GOLDENHOOP_API_TOKEN=$token" "GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT=$allow" > "$tmp/env"
  ln "$tmp/compose.yaml" compose.yaml
  ln "$tmp/env" .env
  unset GOLDENHOOP_VERSION GOLDENHOOP_SERVER_IMAGE GOLDENHOOP_AGENT_LOCAL_ID GOLDENHOOP_DOCKER_GID \
    GOLDENHOOP_API_TOKEN GOLDENHOOP_ALLOW_RUNC_DEVELOPMENT GOLDENHOOP_PORT COMPOSE_PROJECT_NAME COMPOSE_PROFILES
  docker compose --env-file .env -f compose.yaml up --pull never -d
  printf '%s\n' 'Check readiness: docker compose exec -T api goldenhoop profiles'
)

case ${1:-} in
  up) [[ $# == 2 || $# == 3 ]] || die "Usage: $0 up vX.Y.Z [--trusted-local]"
      install_server "${@:2}";;
  resolve-agent) [[ $# == 3 ]] || die "Usage: $0 resolve-agent IMAGE EXPECTED_CONFIG_ID"
                 resolve_agent "$2" "$3";;
  *) die "Usage: $0 up vX.Y.Z [--trusted-local]";;
esac
