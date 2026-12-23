#!/usr/bin/env bash
# Invoke a single reviewed test plan from a trusted enterprise CI step.
# Requires the matching goldenhoop CLI, bash and jq. Never echo credentials.
set +x
set -euo pipefail
: "${GOLDENHOOP_ENDPOINT:?service URL required}"
: "${GOLDENHOOP_API_TOKEN:?set the plan trigger as a masked CI secret}"
: "${GH_PROJECT_ID:?project ID required}"
: "${GH_PLAN_ID:?plan ID required}"
: "${GH_BUILD_ID:?stable build identifier required}"
[[ $GH_BUILD_ID =~ ^[a-zA-Z0-9_.-]{1,72}$ ]] || { echo "Invalid build identifier" >&2; exit 2; }
[[ ${GOLDENHOOP_API_TOKEN} == ghwf_* ]] || { echo "Use the plan trigger, not an administrator token" >&2; exit 2; }
wait_seconds=${GH_WAIT_SECONDS:-1800}
[[ $wait_seconds =~ ^[1-9][0-9]*$ ]] || exit 2
umask 077
# Pass zero files to keep the reviewed inputs. Any arguments replace the entire set.
inputs=()
index=0
for path in "$@"; do
  [[ -f "$path" && ! -L "$path" ]] || { echo "Expected a regular build file" >&2; exit 2; }
  file_id=$(goldenhoop workflow upload "$GH_PROJECT_ID" "$path" --path "$(basename -- "$path")" \
    --key "ci-$GH_BUILD_ID-input-$index" | jq -er '.id')
  inputs+=(--input "$file_id")
  index=$((index+1))
done
run=$(goldenhoop workflow run "$GH_PROJECT_ID" "$GH_PLAN_ID" "${inputs[@]}" \
  --key "ci-$GH_BUILD_ID-run" | jq -er '.run')
echo "GoldenHoop run $run" >&2
goldenhoop workflow results "$GH_PROJECT_ID" "$run" --wait-seconds "$wait_seconds"
