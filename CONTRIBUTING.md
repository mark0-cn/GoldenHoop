# Contributing

Read AGENTS.md and docs/design.md before changing execution, isolation, or public interfaces.

Use focused commits. Include the behavior changed, meaningful validation, and material limitations. Add a real-runtime regression when a boundary depends on the runtime.

Write user guides around a task. State the prerequisites, show the commands
and expected output, and test the example. Keep the English and Chinese
quickstarts in sync. Put implementation and validation notes in the
[developer documentation index](docs/README.md#develop-and-verify).

Link stage summaries and CI runs from documentation. Keep generated reports,
logs and bundles in CI artifacts or the local `artifacts/` directory. Put
reports that a test actually reads in its fixtures directory.

Report security issues using SECURITY.md rather than public issue details.
