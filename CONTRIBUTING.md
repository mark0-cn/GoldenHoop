# Contributing

Read AGENTS.md and docs/design.md before changing execution, isolation, or public interfaces.

Use Rust 1.99 or newer, Python 3.11 or newer, and Git. In a Python virtual
environment, install the SDK's development dependency with
`python -m pip install httpx==0.28.1`. From the repository root run
`python -B scripts/check.py` for the same basic checks as CI, or pass
`docs`, `rust`, or `python` to run a subset. Pull requests that only
change Markdown guides run the documentation checks. Runtime and hardware
coverage is handled by the [stage workflow](docs/development/verification.md).

Use focused commits. Include the behavior changed, meaningful validation, and material limitations. Add a real-runtime regression when a boundary depends on the runtime.

Write user guides around a task. State the prerequisites, show the commands
and expected output, and test the example. Keep the English and Chinese
quickstarts in sync. Update the existing topic in the
[maintainer documentation](docs/development/README.md) when a contract changes.
Record a one-off investigation in its issue or commit.

Link stage summaries and CI runs from documentation. Keep generated reports,
logs and bundles in CI artifacts or the local `artifacts/` directory. Put
reports that a test actually reads in its fixtures directory.

Report security issues using SECURITY.md rather than public issue details.
