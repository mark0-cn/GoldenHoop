#!/usr/bin/env bash
set -euo pipefail

# Used on isolated GitHub-hosted runners. Each case gets its own loaded images
# and runtime state; the archive only contains immutable build outputs.
owned_dir() {
  [[ -n "${CI_GUEST_DIR:-}" && ! -L "$CI_GUEST_DIR" ]]
  local root temp
  root=$(realpath -- "$CI_GUEST_DIR")
  temp=$(realpath -- "$RUNNER_TEMP")
  [[ "$root" == "$temp"/gh-ci-guest.???????? ]]
}

clean_images() {
  local image label kind actual
  for kind in guest inspector; do
    if [[ "$kind" == guest ]]; then
      image=$CI_GUEST_IMAGE
      label=dev.goldenhoop.run
    else
      image=$CI_INSPECTOR_IMAGE
      label=dev.goldenhoop.owner
    fi
    if docker image inspect "$image" >/dev/null 2>&1; then
      actual=$(docker image inspect --format "{{ index .Config.Labels \"$label\" }}" "$image")
      [[ "$actual" == "$CI_GUEST_OWNER" ]]
      docker image rm "$image"
    fi
    ! docker image inspect "$image" >/dev/null 2>&1
  done
}

case "$1" in
  directory)
    scratch=$(mktemp -d "$RUNNER_TEMP/gh-ci-guest.XXXXXXXX")
    printf 'CI_GUEST_DIR=%s\n' "$scratch" >> "$GITHUB_ENV"
    printf 'path=%s\n' "$scratch" >> "$GITHUB_OUTPUT"
    ;;
  pack)
    owned_dir
    install -m 0755 target/release/{goldenhoop-firecracker,goldenhoopd,goldenhoop,goldenhoop-images} "$CI_GUEST_DIR/"
    printf '%s\n' "$GITHUB_SHA" > "$CI_GUEST_DIR/SOURCE_REVISION"
    docker image save "$CI_GUEST_IMAGE" "$CI_INSPECTOR_IMAGE" \
      | zstd -q -T2 -3 -o "$CI_GUEST_DIR/images.tar.zst"
    (
      cd "$CI_GUEST_DIR"
      sha256sum goldenhoop-firecracker goldenhoopd goldenhoop goldenhoop-images SOURCE_REVISION images.tar.zst > SHA256SUMS
    )
    ;;
  install)
    owned_dir
    (
      cd "$CI_GUEST_DIR"
      sha256sum --strict --check SHA256SUMS
      [[ "$(cat SOURCE_REVISION)" == "$GITHUB_SHA" ]]
      zstd -q -dc images.tar.zst | docker image load
    )
    install -d target/release
    for bin in goldenhoop-firecracker goldenhoopd goldenhoop goldenhoop-images; do
      install -m 0755 "$CI_GUEST_DIR/$bin" "target/release/$bin"
    done
    ;;
  clean)
    if [[ -n "${CI_GUEST_DIR:-}" ]]; then
      owned_dir
      rm -rf -- "$CI_GUEST_DIR"
      [[ ! -e "$CI_GUEST_DIR" ]]
    fi
    clean_images
    ;;
  *) exit 2 ;;
esac
