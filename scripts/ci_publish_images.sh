#!/usr/bin/env bash
# Promote accepted Docker archives; the distribution format fixes which roles exist.
set -euo pipefail

[[ "$RELEASE_TAG" =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(alpha|beta|rc)\.[1-9][0-9]*)?$ ]]
[[ "$HUB_NAMESPACE" =~ ^[a-z0-9][a-z0-9_-]{1,62}$ ]]
repo="docker.io/$HUB_NAMESPACE/goldenhoop"
hub="https://hub.docker.com/v2/namespaces/$HUB_NAMESPACE/repositories/goldenhoop"

check_archive() {
  local archive=$1 archive_tag=$2 id=$3 member digest
  member=$(tar -xOf "$archive" manifest.json | jq -er --arg tag "$archive_tag" \
    'select(length == 1 and .[0].RepoTags == [$tag]) | .[0].Config')
  [[ "$member" =~ ^([a-f0-9]{64}\.json|blobs/sha256/[a-f0-9]{64})$ ]]
  digest=$(tar -xOf "$archive" -- "$member" | sha256sum)
  test "sha256:${digest%% *}" = "$id"
}

check_remote() {
  docker buildx imagetools inspect --raw "$1" | jq -e --arg id "$2" '.config.digest == $id' >/dev/null
}

prepare() {
  local scratch manifest receipt revision schema run role filename tag id sha
  scratch=$(mktemp -d "$RUNNER_TEMP/gh-dockerhub-images.XXXXXXXX")
  echo "GH_DOCKERHUB_SCRATCH=$scratch" >> "$GITHUB_ENV"
  manifest="$scratch/GOLDENHOOP-RELEASE.json"
  receipt="$scratch/GOLDENHOOP-DISTRIBUTION.json"
  curl --fail --silent --show-error --retry 3 --max-time 30 "$hub" | \
    jq -e --arg ns "$HUB_NAMESPACE" '.namespace == $ns and .name == "goldenhoop" and .is_private == false' >/dev/null
  revision=$(bash scripts/ci_published_release.sh "$scratch" --pattern GOLDENHOOP-DISTRIBUTION.json)
  sha=$(jq -er '.files["GOLDENHOOP-DISTRIBUTION.json"].sha256 | select(test("^[a-f0-9]{64}$"))' "$manifest")
  printf '%s  %s\n' "$sha" "$receipt" | sha256sum --check
  schema=$(jq -er .format "$manifest")
  run=$(jq -er --arg revision "$revision" --argjson schema "$schema" \
    'select(.source_commit == $revision and .format == ($schema - 1) and .cleanup == "complete") |
     "\(.run_id)-\(.run_attempt)"' "$receipt")
  [[ "$run" =~ ^[1-9][0-9]*-[1-9][0-9]*$ ]]
  local roles=(agent)
  case "$schema" in
    2) ;; # Existing releases never accepted a server image.
    3|4|5|6|7) roles+=(server)
       jq -e '.server.smoke == "passed" and .server.cleanup == "complete" and .server.image_id != .image_id' "$receipt" >/dev/null ;;
    *) return 1 ;;
  esac
  local patterns=()
  for role in "${roles[@]}"; do patterns+=(--pattern "goldenhoop-$role-linux-amd64.tar.gz"); done
  gh release download "$RELEASE_TAG" --repo "$GITHUB_REPOSITORY" --dir "$scratch" "${patterns[@]}"
  for role in "${roles[@]}"; do
    filename="goldenhoop-$role-linux-amd64.tar.gz"
    tag=$RELEASE_TAG
    if [[ "$role" == server ]]; then tag="server-$RELEASE_TAG"; fi
    id=$(jq -er --arg role "$role" 'if $role == "server" then .server.image_id else .image_id end' "$receipt")
    [[ "$id" =~ ^sha256:[a-f0-9]{64}$ ]]
    sha=$(jq -er --arg f "$filename" '.files[$f].sha256 | select(test("^[a-f0-9]{64}$"))' "$manifest")
    test "$(jq -er --arg f "$filename" '.files[$f]' "$receipt")" = "$sha"
    printf '%s  %s\n' "$sha" "$scratch/$filename" | sha256sum --check
    check_archive "$scratch/$filename" "goldenhoop-host-install-$role:$run" "$id"
    printf '%s\t%s\t%s\t%s\t%s\n' "$role" "$tag" "$id" "goldenhoop-host-install-$role:$run" "$filename" >> "$scratch/images"
  done
}

promote() {
  local scratch=$GH_DOCKERHUB_SCRATCH role tag id archive_tag filename status digest
  local hub_token=${HUB_TOKEN:-}
  unset HUB_TOKEN
  # Discover all conflicts before any push. On retry, an existing matching tag is read-only.
  while IFS=$'\t' read -r role tag id archive_tag filename; do
    status=$(curl --silent --show-error --retry 3 --max-time 30 --output /dev/null --write-out '%{http_code}' "$hub/tags/$tag")
    case "$status" in
      200) check_remote "$repo:$tag" "$id" ;;
      404) printf '%s\t%s\t%s\t%s\n' "$tag" "$id" "$archive_tag" "$filename" >> "$scratch/missing" ;;
      *) echo "Docker Hub tag lookup for $tag returned HTTP $status" >&2; return 1 ;;
    esac
  done < "$scratch/images"
  if [[ -s "$scratch/missing" ]]; then
    : "${HUB_USERNAME:?Set DOCKERHUB_USERNAME}" "${hub_token:?Set DOCKERHUB_TOKEN}"
    export DOCKER_CONFIG="$scratch/docker"
    mkdir -m 700 "$DOCKER_CONFIG"
    printf '%s\n' "$hub_token" | docker login docker.io --username "$HUB_USERNAME" --password-stdin
    unset hub_token
    while IFS=$'\t' read -r tag id archive_tag filename; do
      if docker image inspect "$archive_tag" >/dev/null 2>&1 || docker image inspect "$repo:$tag" >/dev/null 2>&1; then
        echo "Refusing to replace a local tag for $tag" >&2; return 1
      fi
      printf '%s\n' "$archive_tag" >> "$scratch/owned"
      docker image load --input "$scratch/$filename"
      test "$(docker image inspect --format '{{.Os}}/{{.Architecture}}' "$archive_tag")" = linux/amd64
      docker image save --output "$scratch/readback.tar" "$archive_tag"
      check_archive "$scratch/readback.tar" "$archive_tag" "$id"
      rm -- "$scratch/readback.tar"
      printf '%s\n' "$repo:$tag" >> "$scratch/owned"
      docker tag "$archive_tag" "$repo:$tag"
      docker image push --platform linux/amd64 "$repo:$tag"
      check_remote "$repo:$tag" "$id"
    done < "$scratch/missing"
    unset DOCKER_CONFIG
  fi
  while IFS=$'\t' read -r role tag id archive_tag filename; do
    digest=$(docker buildx imagetools inspect --format '{{json .Manifest}}' "$repo:$tag" | jq -er .digest)
    [[ "$digest" =~ ^sha256:[0-9a-f]{64}$ ]]
    check_remote "$repo@$digest" "$id"
    printf 'Published %s: `%s:%s`\n\nPull exact image: `docker pull %s@%s`\n\n' \
      "$role" "$repo" "$tag" "$repo" "$digest" >> "$GITHUB_STEP_SUMMARY"
  done < "$scratch/images"
}

clean() {
  local scratch ref
  scratch=$(realpath -- "$GH_DOCKERHUB_SCRATCH")
  [[ "$scratch" == "$(realpath -- "$RUNNER_TEMP")"/gh-dockerhub-images.???????? && ! -L "$GH_DOCKERHUB_SCRATCH" ]]
  trap 'rm -rf -- "$GH_DOCKERHUB_SCRATCH"' EXIT
  if [[ -f "$scratch/owned" ]]; then
    while IFS= read -r ref; do
      if docker image inspect "$ref" >/dev/null 2>&1; then docker image rm "$ref"; fi
    done < "$scratch/owned"
  fi
}

case "$1" in prepare) prepare ;; promote) promote ;; clean) clean ;; *) exit 2 ;; esac
