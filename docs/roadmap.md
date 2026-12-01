# Milestones and acceptance

The objective is the complete platform described in design.md. An early milestone does not redefine v1.0 completion.

M0-M3 have accepted evidence for the tested Linux runc-development/gVisor profiles and retained S3-compatible regression. [M3 Stage acceptance](evidence/m3-native-45839996451-archive.json) passed seven jobs and 63 source-verified reports. [M4 Stage acceptance](evidence/m4-stage-46451195398-report.json) passed 28 required jobs and 91 source-verified reports for Firecracker/KVM and the retained runtime, network and storage contracts. [M5 Stage acceptance](evidence/m5-stage-46636319506-verified.json) added five real Kubernetes reports and passed the retained stage on `eb8588d`. M6 remains open.

| Milestone | Deliverable | Required evidence |
| --- | --- | --- |
| M0 | Domain/API models, state machine, capability/driver interfaces, repository CI and test framework | Format, lint, protocol and invariant tests |
| M1 | Rust API and agent, Docker/gVisor lifecycle, commands, files, TTL, CLI, Rust/Python SDKs | Real create/execute/file/delete cycle, expiry/restart recovery, explicit unavailable-profile refusal |
| M2 | Shell sessions, PTY, code contexts, isolated sessions, diagnostics, artifacts | Actual interaction, retained state and isolation tests |
| M3 | Default-deny egress, dynamic policy, credential broker, audit | Actual filesystem/network/credential boundary and failure-path tests |
| M4 | Firecracker driver, image preparation, disk/memory snapshots, templates | Real KVM driver suite and restore/identity tests |
| M5 | Rust Kubernetes operator, Pod and [node-VM workloads](kubernetes-firecracker.md), pools, batches, volumes | [Real cluster suite, allocation hygiene and recovery tests](m5-stage-acceptance.md) |
| M6 | Installation/upgrades, documentation, benchmarks, complete support matrix, release | [Requirement-by-requirement release gate](m6-release-gate.md) |

Volume-bearing Firecracker installations also require durable ownership and
recovery of their private mount namespace across installation-service failure,
with positive original VM/mount/lease collection before namespace teardown.
A hardware fixture that holds a private namespace is only runtime evidence;
it does not satisfy this M6 installation requirement.

## v1.0 gates

Every implemented reference feature must work on at least one profile. Each of the three runtime families must pass the shared execution contract. A capability that lacks runtime evidence stays unverified, even if its implementation compiles. Unimplemented placeholder APIs in the reference are not existing functionality.

## Out of the initial deployment scope

Multi-tenant public hosting, native Windows/macOS execution hosts, custom hypervisors, and upstream API/SDK migration. These exclusions do not remove the runtime families or feature groups above.
