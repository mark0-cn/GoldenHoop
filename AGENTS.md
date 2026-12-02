# GoldenHoop engineering rules

- Keep production code in Rust, except the Python SDK and workload dependencies.
- Report unavailable or unimplemented capabilities explicitly. Never fall back to a weaker runtime.
- Keep host secrets, daemon sockets, and API credentials out of workloads.
- Require a successful execution result; process launch or stream EOF is insufficient. Confirm
  recovery and completed cleanup from actual runtime observations, including after failures.
- Label Docker resources with GoldenHoop ownership. On success or failure, promptly remove only
  verified task-owned temporary files, containers, and other leftovers. Confirm their absence
  and retain source, useful caches, and validation evidence.
- Choose checks using [Contributing](CONTRIBUTING.md) and the [verification guide](docs/development/verification.md).
  Verify that PR CI ran the relevant real backend and installation checks. The weekly regression
  and release acceptance cover the broader matrix. Keep skipped or unavailable backend and
  hardware checks marked unverified.
- When a substantial runtime or integration problem arises, inspect comparable open-source
  implementations and fixes early. Verify the chosen approach locally.
