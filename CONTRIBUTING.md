# Contributing

## Make your first change

1. Set up Git, Python 3.11 or newer, and the [pinned Rust toolchain](rust-toolchain.toml).
   For Python SDK checks or the full local check, install the SDK in a virtual
   environment with `python -m pip install ./sdk/python` from the repository root.
   To test your checkout on a Linux Docker host, [run the quickstart from source](docs/development/verification.md#run-the-quickstart-from-source).
2. Run the checks for your change from the repository root:
   `python -B scripts/check.py docs`, `python -B scripts/check.py rust`,
   or `python -B scripts/check.py python`. Run `python -B scripts/check.py`
   to run all basic checks.
3. Open a PR against `main`. Explain what changed, what you verified, and any
   limitations. In the PR's **Checks** tab, start with **GoldenHoop PR gate**.
   Use the [verification guide](docs/development/verification.md#read-a-pr-check)
   to see why CI selected a case and where to find its result.

Read the [engineering rules](AGENTS.md) and [architecture](docs/design.md)
before changing execution, isolation, or public interfaces. Use focused commits
and add a real backend regression when the behavior depends on the runtime.

Merge to `main` only with maintainer authorization. The revision being merged
must pass the required checks and reviews and satisfy branch protection.

Write user guides around a task. State the prerequisites, show the commands
and expected output, and test the example. When steps, prerequisites or runtime
behavior change, update the affected guide and review its translation in the
same PR. Update the existing topic in the
[maintainer documentation](docs/development/README.md) when a contract changes.
Update the [project status](docs/progress.md) when stage acceptance or hardware
support changes.
Record a one-off investigation in its issue or commit.

## Preview the documentation site

Edit the installer command in [Downloads](docs/download.md) and the SDK examples
in the [Python/CLI quickstart](docs/quickstart.md) or [Rust quickstart](docs/quickstart-rust.md).
The Rust guide owns the expected output for both SDKs. Follow the
[writing guide](docs/development/writing.md) or [中文写作指南](docs/development/writing.zh-CN.md)
when updating a task. Edit the named source block and open a PR.
With [pre-commit.ci](https://pre-commit.ci/) enabled on GoldenHoop, it commits
the updated Markdown to the PR branch. The normal PR checks run on that commit.
The READMEs reuse the installer and Python example. Translated guides reuse all source blocks.

To preview the update locally, run `python -B scripts/sync_docs.py --write`.
This is also the fallback for bot-authored changes or a branch the app cannot
update. The documentation check reports any stale copies and blocks the merge.

The site renders the [guides](docs/README.md) directly. The
[homepage templates](docs/site/) own the layout and introductory copy;
they load the SDK examples and output by name. Link to the relevant guide for
installation requirements, defaults and supported configurations.

From the repository root, with a Python virtual
environment active, build into an empty directory and check the result:

```bash
python -m pip install --require-hashes -r scripts/pages-requirements.txt
python -B scripts/build_pages.py --output _site
python -B tests/test_pages.py _site
python -m http.server 8000 --bind 127.0.0.1 --directory _site
```

Open `http://127.0.0.1:8000/` for English or `/zh/` for Chinese. Stop the
preview with Ctrl+C. PRs build and check the site; they never deploy it.
After a change to the site reaches `main`, Actions builds the merged site and
verifies that the merged PR's final revision passed **GoldenHoop PR gate**.
Only then does **Deploy documentation** publish the site. A direct push without
a verified PR leaves the live site unchanged. Generated HTML stays out of Git.

Link stage summaries and CI runs from documentation. Keep generated reports,
logs and bundles in CI artifacts or the local `artifacts/` directory. Put
reports that a test actually reads in its fixtures directory.

Report security issues using SECURITY.md rather than public issue details.
