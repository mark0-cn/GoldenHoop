#!/usr/bin/env bash
# Build precisely the site that the link and snippet checks inspect.
set -euo pipefail
python3 -m venv "$RUNNER_TEMP/pages"
python="$RUNNER_TEMP/pages/bin/python"
"$python" -m pip install --require-hashes -r scripts/pages-requirements.txt
if [[ ${1:-} != --published ]]; then
    "$python" -B scripts/build_pages.py --output _site "$@"
    "$python" -B tests/test_pages.py _site
    exit
fi
shift
release_dir=$(mktemp -d "$RUNNER_TEMP/guide-release.XXXXXXXX")
trap 'git worktree remove --force -- "$release_dir/source" 2>/dev/null || true; rm -f -- "$release_dir/GOLDENHOOP-RELEASE.json"; rmdir -- "$release_dir"' EXIT
export RELEASE_TAG
RELEASE_TAG=$(gh release list --repo "$GITHUB_REPOSITORY" --exclude-drafts --limit 1 --json tagName --jq '.[0].tagName')
revision=$(bash scripts/ci_published_release.sh "$release_dir")
git fetch --no-tags --depth=1 origin "refs/tags/$RELEASE_TAG"
test "$(git rev-parse FETCH_HEAD)" = "$revision"
git worktree add --detach "$release_dir/source" "$revision"
unset GH_TOKEN
# Only the reviewed builder on main processes tagged Markdown.
"$python" -B scripts/pages_editions.py prepare "$release_dir/source" "$RELEASE_TAG"
GOLDENHOOP_GUIDE_EDITION="$RELEASE_TAG" GOLDENHOOP_GUIDE_ROOT="$release_dir/source" \
    "$python" -B scripts/build_pages.py --output _site "$@"
GOLDENHOOP_GUIDE_EDITION=main "$python" -B scripts/build_pages.py --output _site/dev "$@"
GOLDENHOOP_GUIDE_ROOT="$release_dir/source" "$python" -B tests/test_pages.py _site
"$python" -B tests/test_pages.py _site/dev
"$python" -B scripts/pages_editions.py archive _site "$RELEASE_TAG" --fetch
"$python" -B tests/test_pages.py _site --editions
