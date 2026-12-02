# Project status

The latest public release is [v0.1.0-alpha.2](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-alpha.2).
Use the [quickstart](quickstart.md) to try it, or check the
[runtime matrix](runtime-capabilities.md) before deploying it on Linux x86-64.

Alpha 2 ships the [verified host binaries, Docker agent and Python and Rust packages](releases/0.1.0-alpha.2.md).

| Area | Latest stage result |
| --- | --- |
| Local workloads | [M3](https://github.com/mark0-cn/GoldenHoop/blob/d22cdb990116217247ffe43b8f883a42a0ccce6b/docs/evidence/m3-native-45839996451-archive.json) passed the tested Docker runc and gVisor profiles and S3-compatible storage contracts. |
| Firecracker | [M4](https://github.com/mark0-cn/GoldenHoop/blob/d22cdb990116217247ffe43b8f883a42a0ccce6b/docs/evidence/m4-stage-46451195398-report.json) passed its combined Firecracker/KVM stage and retained runtime checks. |
| Kubernetes | [M5](../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json) passed its cluster stage on the tested gVisor, Kata and Firecracker configurations. |
| Installation and upgrades | [M6](https://github.com/mark0-cn/GoldenHoop/actions/runs/46806726710) passed for the published Alpha 2 revision `01a19d3`, including the clean install and SDK package compatibility checks. |

The NVIDIA GPU implementation is available for validation on `main`.
**Physical GPU acceptance is pending.** The [stable v1.0 release
procedure](development/release.md) requires a signed report from the real
hardware run.

For feature work and release requirements see the [roadmap](roadmap.md).
For the original development log and per-run references, see the
[historical progress record](https://github.com/mark0-cn/GoldenHoop/blob/5cdb583439b09f7ab5e380992f37b6e583b7444c/docs/progress.md).
