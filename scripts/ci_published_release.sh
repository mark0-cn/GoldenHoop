#!/usr/bin/env bash
set -euo pipefail

# Read only: publishers pass their own download patterns, then verify the
# individual files they intend to upload against this signed manifest.
scratch=$1
shift
[[ "$RELEASE_TAG" =~ ^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(alpha|beta|rc)\.[1-9][0-9]*)?$ ]]
gh release view "$RELEASE_TAG" --repo "$GITHUB_REPOSITORY" --json isDraft --jq .isDraft | grep -Fx false >&2
gh release download "$RELEASE_TAG" --repo "$GITHUB_REPOSITORY" --dir "$scratch" \
  --pattern GOLDENHOOP-RELEASE.json "$@" >&2

manifest="$scratch/GOLDENHOOP-RELEASE.json"
revision=$(jq -er --arg tag "$RELEASE_TAG" --arg version "${RELEASE_TAG#v}" --arg repo "$GITHUB_REPOSITORY" \
  'select((.format == 2 or .format == 3 or .format == 4 or .format == 5 or .format == 6 or .format == 7)
      and .tag == $tag and .version == $version and .repository == $repo) | .source_commit' "$manifest")
base=$(jq -er '.base_commit // .source_commit' "$manifest")
approval=$(jq -er '.approval_commit // .base_commit // .source_commit' "$manifest")
[[ "$revision" =~ ^[0-9a-f]{40}$ && "$base" =~ ^[0-9a-f]{40}$ && "$approval" =~ ^[0-9a-f]{40}$ ]]
test "$(gh api "repos/$GITHUB_REPOSITORY/git/ref/tags/$RELEASE_TAG" --jq '.object | select(.type == "commit") | .sha')" = "$revision"
if [[ "$base" != "$revision" ]]; then
  test "$(gh api "repos/$GITHUB_REPOSITORY/git/commits/$revision" --jq '[.parents[].sha] | join(",")')" = "$base"
fi
gh attestation verify "$manifest" --repo "$GITHUB_REPOSITORY" \
  --signer-workflow "$GITHUB_REPOSITORY/.github/workflows/release-linux.yml" \
  --signer-digest "$approval" --source-ref refs/heads/main --source-digest "$approval" >&2
printf '%s\n' "$revision"
