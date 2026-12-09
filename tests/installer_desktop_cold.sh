#!/usr/bin/env bash
# The preceding guest contract has collected its VM. Install its exact archive, never the checkout.
set -euo pipefail
# Only the small failure report goes to stdout; all ordinary test output stays in the job log.
exec 3>&1 1>&2
package=$(realpath -e "$1")
shopt -s nullglob
archives=("$package"/goldenhoop-desktop-linux-amd64-*.tar.gz)
[[ ${#archives[@]} == 1 && -c /dev/kvm && ! -e /usr/local/bin/goldenhoop-desktop ]]
archive=${archives[0]}; version=${archive##*/goldenhoop-desktop-linux-amd64-}; version=${version%.tar.gz}
scratch=$(mktemp -d /var/tmp/gh-desktop-install.XXXXXXXX)
ctl=/usr/local/bin/goldenhoop-desktop
mode=desktop; stage=check-empty; owned=false
cleanup() {
  local rc=$1 retire_rc=0
  trap - EXIT
  set +e
  if (( rc )); then
    python3 -IB tests/installer_desktop_evidence.py "$scratch" "$mode" "$stage" "$rc" > "$scratch/diagnosis.json" ||
      jq -n --arg m "$mode" --arg s "$stage" --arg sha "$GITHUB_SHA" --arg run "$GITHUB_RUN_ID" \
        --arg attempt "$GITHUB_RUN_ATTEMPT" --argjson rc "$rc" \
        '{result:"failed",failed_mode:$m,failed_step:$s,exit_code:$rc,source_commit:$sha,run_id:$run,run_attempt:$attempt,diagnostics:"unavailable"}' > "$scratch/diagnosis.json"
  fi
  if [[ $owned == true && -x $ctl ]]; then
    "$ctl" uninstall > "$scratch/emergency-retire.json" 3>&-
    retire_rc=$?
    if (( retire_rc )); then echo "fixture retirement failed ($retire_rc)" >&2; fi
  fi
  if (( rc )); then
    # Retirement of this installation is separate from proof that a particular sandbox was collected.
    jq --argjson invoked "$([[ -f $scratch/emergency-retire.json ]] && echo true || echo false)" \
       --argjson status "$retire_rc" '.fixture_retirement = (if $invoked then {exit_code:$status} else {attempted:false} end)' \
       "$scratch/diagnosis.json" >&3
  fi
  if [[ $scratch == /var/tmp/gh-desktop-install.???????? && ! -L $scratch ]]; then
    rm -rf --one-file-system -- "$scratch" || { (( rc )) || rc=1; }
  else
    (( rc )) || rc=1
  fi
  (( rc )) || rc=$retire_rc
  exit "$rc"
}
trap 'cleanup "$?"' EXIT
# Record actual command statuses, including a failure, without publishing raw CLI stderr or credentials.
record() {
  stage=$1; shift
  local base="$scratch/$mode.$stage" rc
  if [[ $stage == smoke ]]; then
    if "$@" 3>&- > "$base.json" 2> "$base.stderr"; then rc=0; else rc=$?; fi
  else
    if "$@" 3>&- > "$base.json"; then rc=0; else rc=$?; fi
  fi
  printf '%d\n' "$rc" > "$base.rc"
  if (( rc )); then echo "$mode $stage failed (exit $rc)" >&2; fi
  return "$rc"
}
python3 -IB tests/installer_desktop_fixture.py empty "$scratch"
owned=true
stage=archive
hash=$(sha256sum "$archive"); hash=${hash%% *}; printf '%s\n' "$hash" > "$scratch/archive.sha256"
tar --no-same-owner -xzf "$archive" -C "$scratch"
record install bash "$scratch/goldenhoop-desktop/install.sh"
record doctor "$ctl" doctor
stage=capture-installation
python3 -IB tests/installer_desktop_fixture.py capture "$scratch"
record smoke "$ctl" smoke
stage=clients
report="$package/desktop-installed-clients.json"
# installed_desktop_clients writes its own JSON even on an assertion failure.
if "${DESKTOP_PYTHON:?}" -B tests/installed_desktop_clients.py --output "$scratch/desktop.clients.json" 3>&-; then rc=0; else rc=$?; fi
printf '%d\n' "$rc" > "$scratch/desktop.clients.rc"
(( rc == 0 )) || exit "$rc"
cp -- "$scratch/desktop.clients.json" "$report"
stage=verify-clients
jq -e --arg src "$GITHUB_SHA" --arg installation "$(cat /etc/goldenhoop-desktop/installation-id)" '
  .result == "passed" and .completed_kvm_cycles == 2 and .browser_generations == 3 and
  .public_cleanup == "complete" and .native_cleanup == "complete" and .python_rust == true and .same_process == true
  and .source_commit == $src and .installation_id == $installation' "$report" >/dev/null
record retire "$ctl" uninstall
cp -- "$scratch/desktop.retire.json" "$scratch/first-retired.json"
stage=check-retired
for unit in goldenhoop-desktop-{api,worker}.service; do
  if systemctl is-active --quiet "$unit"; then echo "$unit still active" >&2; exit 1; fi
done
python3 -IB tests/installer_desktop_fixture.py detach "$scratch"
# The first installation has retired and no paths or units remain. Its verified
# task-private files can now be removed before copying a second native payload.
rm -rf --one-file-system -- "$scratch/retired"
mode=commands-only; stage=preflight
bash "$scratch/goldenhoop-desktop/install.sh" --check --commands-only 3>&-
record install bash "$scratch/goldenhoop-desktop/install.sh" --commands-only
record doctor "$ctl" doctor
record smoke "$ctl" smoke
record check-disabled-route python3 -IB tests/installer_desktop_fixture.py check-disabled-route "$scratch"
record retire "$ctl" uninstall
stage=verify-receipts
command_report=$(jq -ces --arg first "$(jq -er .retired "$scratch/first-retired.json")" --arg v "$version" '
  .[0] as $d | .[1] as $s | .[2] as $route | .[3] as $u | select($d.mode=="commands-only" and $d.version==$v and
    $d.installation_id!=$first and $d.installation_id==$u.retired and $s.profile=="local-firecracker" and
    $s.desktop=="disabled" and $s.command==true and $s.files=="verified" and $s.cleanup=="complete" and
    $route.anonymous_http_status==401 and $route.desktop_http_status==404) |
  {installation_id:$d.installation_id,sandbox_id:$s.sandbox_id,profile:$s.profile,command:$s.command,
    files:$s.files,cleanup:$s.cleanup,anonymous_http_status:$route.anonymous_http_status,
    desktop_http_status:$route.desktop_http_status,retired:$u.retired}' \
  "$scratch/commands-only.doctor.json" "$scratch/commands-only.smoke.json" \
  "$scratch/commands-only.check-disabled-route.json" "$scratch/commands-only.retire.json")
clients=$(sha256sum "$report"); clients=${clients%% *}
jq -n --arg version "$version" --arg sha "$hash" --arg src "$GITHUB_SHA" --arg run "$GITHUB_RUN_ID" \
  --arg attempt "$GITHUB_RUN_ATTEMPT" --arg clients "$clients" --argjson commands "$command_report" '{version:$version, archive_sha256:$sha, source_commit:$src,run_id:$run, clients_sha256:$clients,commands_only:$commands,
  run_attempt:$attempt, result:"passed", kernel:"kvm",install:true, doctor:true, smoke:true, uninstall:true}' \
  > "$package/desktop-cold-install.json"
chmod 0644 "$archive" "$package/desktop-cold-install.json" "$report"
