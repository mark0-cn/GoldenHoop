# Contributing

Read AGENTS.md and docs/design.md before changing execution, isolation, or public interfaces.

Use Rust 1.99 or newer, Python 3.11 or newer, and Git. In a Python virtual
environment, install the SDK and its dependencies with
`python -m pip install ./sdk/python`. From the repository root run
`python -B scripts/check.py` for the same basic checks as CI, or pass
`docs`, `rust`, or `python` to run a subset. PR CI automatically selects suites
that match the changed files, including real backend and installation checks.
The [verification guide](docs/development/verification.md) explains what runs
on a PR, in the weekly regression, and before a release.

Use focused commits. Include the behavior changed, meaningful validation, and material limitations. Add a real-runtime regression when a boundary depends on the runtime.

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
