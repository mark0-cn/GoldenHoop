#!/usr/bin/env bash
# Build only from the accepted host archive, never from the release job's source.
set -euo pipefail
if [[ $# != 5 ]]; then
  echo "usage: $0 HOST_ARCHIVE HOST_SHA256 AGENT_CONFIG_ID SERVER_TAG VERSION" >&2
  exit 64
fi
archive=$1
host_sha=$2
agent_id=$3
tag=$4
version=$5
[[ -f "$archive" && "$host_sha" =~ ^[0-9a-f]{64}$ && "$agent_id" =~ ^sha256:[0-9a-f]{64}$ ]]
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?$ ]]
root=$(cd -- "$(dirname -- "$0")/.." && pwd)
context=$(mktemp -d)
trap 'rm -f -- "$context/Dockerfile" "$context/host.tar.gz"; rmdir -- "$context"' EXIT
cp -- "$archive" "$context/host.tar.gz"
cp -- "$root/images/server/Dockerfile" "$context/Dockerfile"
labels=()
compose_sha=$(sha256sum "$root/packaging/docker/compose.yaml" | cut -d' ' -f1)
if [[ -n "${GOLDENHOOP_BUILD_OWNER:-}" ]]; then
  labels+=(--label "dev.goldenhoop.fixture=$GOLDENHOOP_BUILD_OWNER")
fi
docker build --platform linux/amd64 --tag "$tag" "${labels[@]}" \
  --build-arg HOST_ARCHIVE_SHA256="$host_sha" --build-arg AGENT_CONFIG_ID="$agent_id" \
  --build-arg RELEASE_VERSION="$version" --build-arg COMPOSE_SHA256="$compose_sha" "$context"
