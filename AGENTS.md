# GoldenHoop engineering rules

## Isolation and cleanup

- Report unavailable or unimplemented capabilities explicitly. Never fall back to a weaker runtime.
- Keep host secrets, daemon sockets, and API credentials out of workloads.
- Require a successful execution result; process launch or stream EOF is insufficient. Confirm
  recovery and completed cleanup from actual runtime observations, including after failures.
- Label Docker resources with GoldenHoop ownership. On success or failure, promptly remove only
  verified task-owned temporary files, containers, and other leftovers. Confirm their absence
  and retain source, useful caches, and validation evidence.

## Rust code

- Keep production code in Rust, except the Python SDK and workload dependencies. Follow existing
  module and naming conventions and use rustfmt and Clippy through the repository checks. Return
  typed errors for invalid inputs and backend failures in production paths.
- Use `//!` for crate and module responsibilities that are not obvious from the code. Use `///`
  to explain public API behavior: what success proves, caller preconditions, side effects, and
  retry, timeout, or cancellation behavior where applicable. Omit field comments that only
  restate the name; document units, limits, or defaults if callers cannot infer them. Use
  `# Errors` when callers need to distinguish failure cases.
- Use `//` for non-obvious decisions and invariants, especially around isolation, ordering, resource
  ownership, and recovery. Keep comments in sync with behavior and omit comments that repeat code.
- Put a `// SAFETY:` comment immediately above each new or changed `unsafe` block or implementation.
  Identify the checks, ownership, or type invariants that make it sound. Document caller obligations
  under `# Safety` on unsafe APIs.
- Preserve public compatibility unless a breaking change is explicitly approved. Verify affected
  SDKs, CLI behavior, and examples. For changes to the documented core HTTP contract, regenerate
  OpenAPI from the Rust source as described in the [HTTP reference](docs/control.md).

## Validation

- Follow the [verification guide](docs/development/verification.md) to select checks and confirm
  that PR CI covered the required cases. Verify the target before running real-backend checks.
  Keep skipped or unavailable runtime and hardware checks marked unverified.
- When a substantial runtime or integration problem arises, inspect comparable open-source
  implementations and fixes early. Verify the chosen approach locally.
