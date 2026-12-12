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
# Use the reviewed builder from main for both editions. Older release trees
# have SDK examples pinned to an even earlier tag. Re-pin only the examples.
GOLDENHOOP_GUIDE_ROOT="$release_dir/source" "$python" -B - <<'PY'
import os, sys
from pathlib import Path
sys.path.insert(0, "scripts")
import release_version
release_version.ROOT = Path(os.environ["GOLDENHOOP_GUIDE_ROOT"])
for path, content in release_version.guide_edits(os.environ["RELEASE_TAG"][1:]).items():
    release_version.write(path, content)
PY
GOLDENHOOP_GUIDE_EDITION="$RELEASE_TAG" GOLDENHOOP_GUIDE_ROOT="$release_dir/source" \
    "$python" -B scripts/build_pages.py --output _site "$@"
GOLDENHOOP_GUIDE_EDITION=main "$python" -B scripts/build_pages.py --output _site/dev "$@"
GOLDENHOOP_GUIDE_ROOT="$release_dir/source" "$python" -B tests/test_pages.py _site
"$python" -B tests/test_pages.py _site/dev
