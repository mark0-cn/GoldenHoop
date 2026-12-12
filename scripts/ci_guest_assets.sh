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

require_image() {
  local image=$1 label=$2 task=$3 actual
  actual=$(docker image inspect --format "{{ index .Config.Labels \"$label\" }} {{ index .Config.Labels \"dev.goldenhoop.task\" }}" "$image")
  [[ "$actual" == "$CI_GUEST_OWNER $task" ]]
}

clean_images() {
  local image label task remaining
  while read -r image label task; do
    if docker image inspect "$image" >/dev/null 2>&1; then
      require_image "$image" "$label" "$task"
      docker image rm "$image"
    fi
    remaining=$(docker image ls --quiet --filter "reference=$image")
    [[ -z "$remaining" ]]
  done <<EOF
$CI_GUEST_IMAGE dev.goldenhoop.run m4-guest
$CI_INSPECTOR_IMAGE dev.goldenhoop.owner m4-image-builder-fixture
EOF
}

case "$1" in
  directory)
    scratch=$(mktemp -d "$RUNNER_TEMP/gh-ci-guest.XXXXXXXX")
    printf 'CI_GUEST_DIR=%s\n' "$scratch" >> "$GITHUB_ENV"
    printf 'path=%s\n' "$scratch" >> "$GITHUB_OUTPUT"
    ;;
  upstream)
    owned_dir
    PYTHONPATH=tests python3 -B - <<'PY'
import json, os, shutil
from pathlib import Path
from firecracker_guest_contract import download

cache = Path(os.environ["RUNNER_TEMP"]) / "goldenhoop-firecracker-inputs"
shared = Path(os.environ["CI_GUEST_DIR"]) / "upstream"
pins = json.loads(Path("images/microvm/upstream.json").read_bytes())
shared.mkdir()
hit = os.environ["CACHE_HIT"] == "true"
files = {"firecracker": "firecracker.tgz", "kernel": "kernel"}
for name, filename in files.items():
    dest = shared / filename
    if hit and not cache.is_symlink():
        try:
            download(pins[name], dest, from_file=cache / filename)
            continue
        except (OSError, ValueError, AssertionError) as error:
            print(f"::warning::Ignoring invalid Firecracker cache entry {filename}: {error}", flush=True)
    download(pins[name], dest)

# Entries are immutable. Only offer a fresh cache on a miss; never write
# through a partial restore. The guest artifact is already verified.
if not hit:
    try:
        cache.mkdir()
        for filename in files.values():
            shutil.copyfile(shared / filename, cache / filename)
    except OSError as error:
        print(f"::warning::Skipping Firecracker cache save: {error}", flush=True)
    else:
        with open(os.environ["GITHUB_OUTPUT"], "a") as outputs:
            print("cacheable=true", file=outputs)
PY
    ;;
  pack)
    owned_dir
    install -m 0755 target/release/{goldenhoop-firecracker,goldenhoopd,goldenhoop,goldenhoop-images} "$CI_GUEST_DIR/"
    printf '%s\n' "$GITHUB_SHA" > "$CI_GUEST_DIR/SOURCE_REVISION"
    printf '%s\n' "$CI_GUEST_OWNER" > "$CI_GUEST_DIR/BUILD_OWNER"
    docker image save "$CI_GUEST_IMAGE" "$CI_INSPECTOR_IMAGE" \
      | zstd -q -T2 -3 -o "$CI_GUEST_DIR/images.tar.zst"
    (
      cd "$CI_GUEST_DIR"
      sha256sum goldenhoop-firecracker goldenhoopd goldenhoop goldenhoop-images SOURCE_REVISION BUILD_OWNER images.tar.zst \
        upstream/firecracker.tgz upstream/kernel > SHA256SUMS
    )
    ;;
  install)
    owned_dir
    (
      cd "$CI_GUEST_DIR"
      sha256sum --strict --check SHA256SUMS
      [[ "$(cat SOURCE_REVISION)" == "$GITHUB_SHA" ]]
      [[ "$(cat BUILD_OWNER)" == "$CI_GUEST_OWNER" ]]
      zstd -q -dc images.tar.zst | docker image load
    )
    require_image "$CI_GUEST_IMAGE" dev.goldenhoop.run m4-guest
    require_image "$CI_INSPECTOR_IMAGE" dev.goldenhoop.owner m4-image-builder-fixture
    # A partial rust-cache restore prunes target/ before the cgroup tests
    # compile. Keep the verified executables in their own per-job directory.
    for bin in goldenhoop-firecracker goldenhoopd goldenhoop goldenhoop-images; do
      [[ -f "$CI_GUEST_DIR/$bin" && ! -L "$CI_GUEST_DIR/$bin" ]]
      chmod 0555 "$CI_GUEST_DIR/$bin"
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
