#!/usr/bin/env bash
# Build precisely the site that the link and snippet checks inspect.
set -euo pipefail
python3 -m venv "$RUNNER_TEMP/pages"
python="$RUNNER_TEMP/pages/bin/python"
"$python" -m pip install --require-hashes -r scripts/pages-requirements.txt
"$python" -B scripts/build_pages.py --output _site "$@"
"$python" -B tests/test_pages.py _site
