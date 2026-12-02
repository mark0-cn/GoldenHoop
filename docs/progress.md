# Project status

The public release is [v0.1.0-alpha.1](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-alpha.1).
Use the [quickstart](quickstart.md) to try it, or check the
[runtime matrix](runtime-capabilities.md) before deploying it on Linux x86-64.

The Alpha 2 candidate adds a [tested-distribution gate](development/release.md#sdk-and-agent-packages)
for the prebuilt agent and SDK packages. Cargo's standalone package verification
and the release verifier's mismatched-distribution rejection tests pass.
The combined stage verifies the exact candidate before publication.

| Area | Latest stage result |
| --- | --- |
| Local workloads | [M3](https://github.com/mark0-cn/GoldenHoop/blob/d22cdb990116217247ffe43b8f883a42a0ccce6b/docs/evidence/m3-native-45839996451-archive.json) passed the tested Docker runc and gVisor profiles and S3-compatible storage contracts. |
| Firecracker | [M4](https://github.com/mark0-cn/GoldenHoop/blob/d22cdb990116217247ffe43b8f883a42a0ccce6b/docs/evidence/m4-stage-46451195398-report.json) passed its combined Firecracker/KVM stage and retained runtime checks. |
| Kubernetes | [M5](../tests/fixtures/milestone-receipts/m5-stage-46636319506-verified.json) passed its cluster stage on the tested gVisor, Kata and Firecracker configurations. |
| Installation and upgrades | [M6](https://github.com/mark0-cn/GoldenHoop/actions/runs/46766771277) passed for candidate `d7b6365`. The published alpha is from the earlier accepted revision `9d2fcce`. |

The NVIDIA GPU implementation is available for validation on `main`.
**Physical GPU acceptance is pending.** The [stable v1.0 release
procedure](development/release.md) requires a signed report from the real
hardware run.

For feature work and release requirements see the [roadmap](roadmap.md).
For the original development log and per-run references, see the
[historical progress record](https://github.com/mark0-cn/GoldenHoop/blob/5cdb583439b09f7ab5e380992f37b6e583b7444c/docs/progress.md).
