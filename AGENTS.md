# Engineering requirements

- Preserve the historical scope in docs/roadmap.md. Name new work and acceptance by capability and publish versions by version number.
- Keep production code in Rust, except the Python SDK and workload dependencies.
- Never advertise an unavailable or unimplemented capability. Never fall back to a weaker runtime.
- A process launch or stream EOF is not execution success. A failed operation is not completed cleanup.
- Do not place host secrets, daemon sockets, or API credentials inside a workload.
- Use actual runtime observations for recovery and cleanup evidence.
- Scope Docker resources with GoldenHoop ownership labels. Never delete unrelated resources.
- Clean task-owned temporary files, containers and failed-run leftovers promptly, including failure paths. Verify their absence; retain source, useful development caches and validation evidence.
- Run cargo fmt --all --check, cargo clippy --workspace --all-targets -- -D warnings, and cargo test --workspace for Rust changes.
- Real-backend tests are separate release gates. Skipped hardware tests must remain unverified.
- Keep docs/progress.md current with concrete implementation and validation evidence.
