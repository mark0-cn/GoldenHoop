# Contributing

## Make your first change

1. Set up Git, Python 3.11 or newer, and the [pinned Rust toolchain](rust-toolchain.toml).
   For Python SDK checks or the full local check, install the SDK in a virtual
   environment with `python -m pip install ./sdk/python` from the repository root.
   To run the service from source, follow the [quickstart](docs/quickstart.md).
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
and expected output, and test the example. Keep the English and Chinese
quickstarts in sync. Update the affected guide when user-visible behavior or
deployment prerequisites change. Update the existing topic in the
[maintainer documentation](docs/development/README.md) when a contract changes.
Update the [project status](docs/progress.md) when stage acceptance or hardware
support changes.
Record a one-off investigation in its issue or commit.

Link stage summaries and CI runs from documentation. Keep generated reports,
logs and bundles in CI artifacts or the local `artifacts/` directory. Put
reports that a test actually reads in its fixtures directory.

Report security issues using SECURITY.md rather than public issue details.
