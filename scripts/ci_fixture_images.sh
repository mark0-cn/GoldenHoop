#!/usr/bin/env bash
# Move the immutable images, never containers, volumes or cluster state.
set -euo pipefail
mode=${1:?build, load or clean}
family=${2:?network, languages or gvisor}
[[ $GITHUB_RUN_ID =~ ^[0-9]+$ && $GITHUB_SHA =~ ^[0-9a-f]{40}$ ]]
base="goldenhoop-ci-gvisor-agent:$GITHUB_SHA"
case "$family" in
  languages) images=(goldenhoop-agent:test); archive=target/ci-fixtures/languages-agent.tar ;;
  network) images=(goldenhoop-network-fixture:test goldenhoop-egress:test goldenhoop-agent:test)
           archive=target/ci-fixtures/network-images.tar ;;
  gvisor)  images=("$base"); archive=target/ci-fixtures/gvisor-agent.tar ;;
  *) exit 2 ;;
esac
owner="$GITHUB_RUN_ID-$GITHUB_SHA"
label=dev.goldenhoop.ci-fixture

absent() {
  local id
  id=$(docker image ls --quiet --filter "reference=$1") || return 1
  [[ -z $id ]]
}

owned() {
  local observed
  observed=$(docker image inspect --format "{{index .Config.Labels \"$label\"}}" "$1") || return 1
  [[ $observed == "$owner" ]]
}

clean() {
  local tag containers
  for tag in "${images[@]}"; do
    if ! absent "$tag"; then
      owned "$tag" || { echo "Refusing to remove unowned image: $tag" >&2; return 1; }
      containers=$(docker ps -aq --filter "ancestor=$tag") || return 1
      [[ -z $containers ]] || return 1
      docker image rm --no-prune "$tag" || return 1
      absent "$tag" || return 1
    fi
  done
}

case "$mode" in
  clean) clean; exit ;;
  load|build) for tag in "${images[@]}"; do absent "$tag" || exit 1; done ;;
  *) exit 2 ;;
esac
if [[ $mode == build ]]; then
  [[ ! -e $archive && ! -L $archive ]]
  mkdir -p "$(dirname "$archive")"
  trap 'rc=$?; clean || rc=1; if (( rc != 0 )); then rm -f -- "$archive"; fi; exit "$rc"' EXIT
  args=(--build-arg VALIDATE_WORKSPACE=0 --label "$label=$owner" -f images/agent/Dockerfile)
  if [[ $family == languages ]]; then
    docker build "${args[@]}" --label dev.goldenhoop.build=ci-agent --target agent -t goldenhoop-agent:test .
  elif [[ $family == network ]]; then
    docker build "${args[@]}" --label dev.goldenhoop.build=network-prototype -t goldenhoop-agent:test .
    docker build "${args[@]}" --target host-egress -t goldenhoop-egress:test .
    docker build --label "$label=$owner" -f tests/fixtures/network.Dockerfile -t goldenhoop-network-fixture:test .
  else
    docker build "${args[@]}" --target agent -t "$base" .
  fi
  for tag in "${images[@]}"; do owned "$tag"; done
  docker save --output "$archive" "${images[@]}"
else
  [[ -f $archive && ! -L $archive ]]
  if [[ $family == gvisor ]]; then
    [[ $OWNER =~ ^${GITHUB_RUN_ID}-[0-9]+-(lifecycle|volumes)$ ]]
    absent "goldenhoop-m5-agent:$OWNER"
    trap 'rc=$?; clean || exit 1; exit "$rc"' EXIT
  fi
  docker load --input "$archive"
  for tag in "${images[@]}"; do owned "$tag"; done
  if [[ $family == gvisor ]]; then
    # Keep the per-case ownership proof used at cluster teardown, without rebuilding Rust.
    printf 'ARG BASE\nFROM ${BASE}\n' | docker build --build-arg "BASE=$base" \
      --label "dev.goldenhoop.fixture=$OWNER" -t "goldenhoop-m5-agent:$OWNER" -
  fi
  rm -- "$archive"
fi
