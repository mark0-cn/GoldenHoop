#!/usr/bin/env bash
set -euo pipefail
umask 077
[[ ${GITHUB_ACTIONS:-} == true && ${GH_TEST_RUNNER:-} == github-hosted && -c /dev/kvm ]]
[[ $# == 4 || $# == 6 ]]
action=$1 ubuntu=$2 mode=$3 input=$(realpath -e -- "$4")
[[ $action == prepare || $action == test || $action == test-multinode ]]
[[ $mode == docker || $mode == k3s || $mode == both ]]
if [[ $action == test-multinode ]]; then
  [[ $# == 6 && $ubuntu == 24.04 && $mode == k3s ]]
fi
case $ubuntu in
  22.04) release=jammy/release-20261210 ;;
  24.04) release=noble/release-20261203 ;;
  *) exit 1 ;;
esac
keyring=/usr/share/keyrings/ubuntu-cloudimage-keyring.gpg
test -r "$keyring"
scratch=$(mktemp -d "$RUNNER_TEMP/gh-offline-build.XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
base="https://cloud-images.ubuntu.com/minimal/releases/$release"
image="ubuntu-$ubuntu-minimal-cloudimg-amd64.img"
fetch() {
  curl -q -fsSL --retry 3 --proto '=https' --proto-redir '=https' "$base/$1" -o "$scratch/$1"
}
fetch SHA256SUMS
fetch SHA256SUMS.gpg
gpgv --keyring "$keyring" "$scratch/SHA256SUMS.gpg" "$scratch/SHA256SUMS"
mapfile -t allowed < <(awk -v img="$image" '$2==img || $2=="*"img {print $1}' "$scratch/SHA256SUMS")
[[ ${#allowed[@]} == 1 && ${allowed[0]} =~ ^[a-f0-9]{64}$ ]]
fetch "$image"
(cd "$scratch"; printf '%s  %s\n' "${allowed[0]}" "$image" | sha256sum --strict --check -)
version=$(python3 -B -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["workspace"]["package"]["version"])')
dependency_name="goldenhoop-deps-ubuntu-$ubuntu-amd64-$mode-$version.tar.gz"
if [[ $action == prepare ]]; then
  LIBGUESTFS_BACKEND=direct virt-cat -a "$scratch/$image" /var/lib/dpkg/status >"$scratch/base.status"
  [[ -s $scratch/base.status ]]
  # Resolve against the signed image's release day. A rolling archive can
  # require a newer perl-base than the one installed in this fixed image.
  snapshot="${release##*-}T120000Z"
  python3 -B scripts/prepare_installer_offline.py --ubuntu "$ubuntu" --mode "$mode" --snapshot "$snapshot" --allow-signed-archive \
    --release "$version" --base-status "$scratch/base.status" --output "$input/$dependency_name"
  python3 -B - "$input" "$dependency_name" "$scratch/base.status" "${allowed[0]}" "$ubuntu" "$mode" "$version" <<'PY'
import hashlib
import json
import os
import sys
from pathlib import Path
input, name, status, image, distro, mode, release = sys.argv[1:]
root = Path(input)
pack = root / name
def sha(path):
    with Path(path).open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()
item = {"release": release, "arch": "amd64", "ubuntu": distro, "mode": mode, "filename": name, "size": pack.stat().st_size,
        "sha256": sha(pack), "base_status_sha256": sha(status), "image_sha256": image,
        "source_commit": os.environ["GITHUB_SHA"], "attempt": int(os.environ["GITHUB_RUN_ATTEMPT"]), "run_id": os.environ["GITHUB_RUN_ID"]}
(root / "offline-deps-catalog.json").write_text(json.dumps(item, sort_keys=True) + "\n")
PY
  exit 0
fi
[[ $# == 6 ]]
report=$5
archive_dir=$(realpath -e -- "$6")
entry="$input/goldenhoop-install.sh"
release_archive="$input/release.tar.gz"
dependency_sha=$(PYTHONPATH=tests python3 -B - "$input" "$archive_dir" "$dependency_name" "${allowed[0]}" "$version" <<'PY'
import os
from pathlib import Path
import sys
from installer_dependency_release import records, verify_pack
src, packs, filename, image, version = sys.argv[1:]
item = records(Path(src) / "dependencies-index.json", version, os.environ["GITHUB_SHA"], os.environ["GITHUB_RUN_ID"])[filename]
assert item["image_sha256"] == image
verify_pack(Path(packs), item)
print(item["sha256"])
PY
)
runner=(-B tests/installer_offline_vm.py "$mode")
if [[ $action == test-multinode ]]; then
  runner=(-IB tests/installer_multinode_vm.py)
  export GH_MULTINODE_PACK_ZIP_SHA256
  GH_MULTINODE_PACK_ZIP_SHA256=$(jq -er --arg name "$dependency_name" --arg id "$GH_MULTINODE_PACK_ARTIFACT" \
    '.[$name] | select((.artifact_id | tostring) == $id) | .artifact_sha256' "$input/dependencies-index.json")
fi
python3 "${runner[@]}" --image "$scratch/$image" --image-sha256 "${allowed[0]}" \
  --entry "$entry" --entry-sha256 "$(sha256sum "$entry" | cut -d' ' -f1)" \
  --release "$release_archive" --release-sha256 "$(sha256sum "$release_archive" | cut -d' ' -f1)" \
  --dependencies "$archive_dir/$dependency_name" --dependency-name "$dependency_name" --dependency-sha256 "$dependency_sha" \
  --output "$report"
if [[ $action == test-multinode ]]; then exit 0; fi
PYTHONPATH=tests python3 -B - "$input" "$dependency_name" "$report" "$version" <<'PY'
import json
import os
from pathlib import Path
import sys
from installer_dependency_release import passes, records, sha256
src, name, result, version = sys.argv[1:]
src, result = Path(src), Path(result)
source, run = os.environ["GITHUB_SHA"], os.environ["GITHUB_RUN_ID"]
item = records(src / "dependencies-index.json", version, source, run)[name]
report = json.loads(result.read_bytes())
passes(item, report, sha256(src / "goldenhoop-install.sh"))
report.update(source_commit=source, run_id=run, run_attempt=int(os.environ["GITHUB_RUN_ATTEMPT"]))
result.write_text(json.dumps(report, indent=2, sort_keys=True) + "\n")
PY
