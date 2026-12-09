#!/usr/bin/env bash
# The preceding guest contract has collected its VM. Install its exact archive, never the checkout.
set -euo pipefail
package=$(realpath -e "$1")
shopt -s nullglob
archives=("$package"/goldenhoop-desktop-linux-amd64-*.tar.gz)
[[ ${#archives[@]} == 1 && -c /dev/kvm && ! -e /usr/local/bin/goldenhoop-desktop ]]
archive=${archives[0]}; version=${archive##*/goldenhoop-desktop-linux-amd64-}; version=${version%.tar.gz}
scratch=$(mktemp -d /var/tmp/gh-desktop-install.XXXXXXXX)
ctl=/usr/local/bin/goldenhoop-desktop
python3 -IB tests/installer_desktop_fixture.py empty "$scratch"
cleanup() {
  if [[ -x $ctl ]]; then "$ctl" uninstall; fi
  [[ $scratch == /var/tmp/gh-desktop-install.???????? && ! -L $scratch ]]
  rm -rf --one-file-system -- "$scratch"
}
trap cleanup EXIT
tar --no-same-owner -xzf "$archive" -C "$scratch"
bash "$scratch/goldenhoop-desktop/install.sh"
"$ctl" doctor
python3 -IB tests/installer_desktop_fixture.py capture "$scratch"
"$ctl" smoke
report="$package/desktop-installed-clients.json"
"${DESKTOP_PYTHON:?}" -B tests/installed_desktop_clients.py --output "$report"
jq -e --arg src "$GITHUB_SHA" --arg installation "$(cat /etc/goldenhoop-desktop/installation-id)" '
  .result == "passed" and .completed_kvm_cycles == 2 and .browser_generations == 3 and
  .public_cleanup == "complete" and .native_cleanup == "complete" and .python_rust == true and .same_process == true
  and .source_commit == $src and .installation_id == $installation' "$report" >/dev/null
"$ctl" uninstall > "$scratch/first-retired.json"
for unit in goldenhoop-desktop-{api,worker}.service; do
  if systemctl is-active --quiet "$unit"; then echo "$unit still active" >&2; exit 1; fi
done
python3 -IB tests/installer_desktop_fixture.py detach "$scratch"
# The first installation has retired and no paths or units remain. Its verified
# task-private files can now be removed before copying a second native payload.
rm -rf --one-file-system -- "$scratch/retired"
bash "$scratch/goldenhoop-desktop/install.sh" --check --commands-only
bash "$scratch/goldenhoop-desktop/install.sh" --commands-only
"$ctl" doctor > "$scratch/command-doctor.json"
"$ctl" smoke > "$scratch/command-smoke.json"
status=$(curl --noproxy '*' --silent --show-error --max-time 5 --output /dev/null --write-out '%{http_code}' http://127.0.0.1:17892/desktop/defaults.json)
[[ $status == 404 ]]
"$ctl" uninstall > "$scratch/command-retired.json"
command_report=$(jq -ces --arg first "$(jq -er .retired "$scratch/first-retired.json")" --arg v "$version" '
  .[0] as $d | .[1] as $s | .[2] as $u | select($d.mode=="commands-only" and $d.version==$v and
    $d.installation_id!=$first and $d.installation_id==$u.retired and $s.profile=="local-firecracker" and
    $s.desktop=="disabled" and $s.command==true and $s.files=="verified" and $s.cleanup=="complete") |
  {installation_id:$d.installation_id,sandbox_id:$s.sandbox_id,profile:$s.profile,command:$s.command,
    files:$s.files,cleanup:$s.cleanup,desktop_http_status:404,retired:$u.retired}' \
  "$scratch/command-doctor.json" "$scratch/command-smoke.json" "$scratch/command-retired.json")
hash=$(sha256sum "$archive"); hash=${hash%% *}; clients=$(sha256sum "$report"); clients=${clients%% *}
jq -n --arg version "$version" --arg sha "$hash" --arg src "$GITHUB_SHA" --arg run "$GITHUB_RUN_ID" \
  --arg attempt "$GITHUB_RUN_ATTEMPT" --arg clients "$clients" --argjson commands "$command_report" '{version:$version, archive_sha256:$sha, source_commit:$src,run_id:$run, clients_sha256:$clients,commands_only:$commands,
  run_attempt:$attempt, result:"passed", kernel:"kvm",install:true, doctor:true, smoke:true, uninstall:true}' \
  > "$package/desktop-cold-install.json"
chmod 0644 "$archive" "$package/desktop-cold-install.json" "$report"
