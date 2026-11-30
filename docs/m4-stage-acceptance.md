# M4 stage acceptance

Run **Stage acceptance** against the intended candidate commit once the
focused Firecracker volume gate passes. If the candidate only changes
unrelated CI configuration or documentation after that focused run,
compare every source fingerprint in the focused receipt against the
candidate's Git blobs first. For a Rust fixture correction, also prove
any differing captured bytes are confined to the test module and rerun
that fixture. The focused run establishes readiness to
start the stage; all required stage reports still come from the actual
candidate commit.

The software matrix and the retained runtime, network and S3 jobs
remain required. The runc runtime job also runs the complete Rust checks
inside the Linux image build, including tests that need root in that
environment. The other runtime variant, kernel fixture, and the stage's
network and S3 image builds do not repeat that workspace check. They
still build the actual images and run all their backend contracts.
Standalone kernel image builds, network and storage runs keep their
workspace validation.

The runtime job allows 75 minutes for its complete build and verification,
with up to 25 minutes for the public API step. This keeps the container's
root workspace checks and reserves time for collection checks and evidence
upload. A timeout still fails the stage; a missing report or unconfirmed
collection cannot be accepted.

| Area | Required coverage in the stage run |
| --- | --- |
| Software and retained contracts | Linux and Windows workspace tests, Linux static guest ABI, Python SDK, actual runc-development/gVisor behavior and network enforcement, S3 storage |
| Firecracker lifecycle | Real KVM prerequisites, guest and public command lifecycle, original manager/allocation/cgroup/root recovery, checkpoint capture and private continuation |
| Prepared images | Isolated preparation and recovery, actual guest boot and placement, with separate trace cleanup evidence |
| Memory and rootfs | Positive native memory restore, original restore cut recovery, configured/prepared public memory and rootfs restore, rootfs freeze, inspection and independent cold boots |
| Templates | Catalog, durable pins, original allocation, startup task residency and recovery |
| Volumes | Isolated formatting, original backing and mount aliases, full private capture/restore and installed/public volume snapshot proofs |

The [stage report verifier](../tests/m4_stage_report.py) expects 28 required
jobs and 91 reports. It records the run and source revision, SHA-256 of each
report, source fingerprints checked against Git blobs, and any missing or
unconfirmed evidence. Each of the runtime contracts requires completed
collection. A diagnostic trace also requires removal of its owned trace
directory; the trace does not establish an additional runtime capability.
The volume gate must include its private and public suites, with the
installed snapshot probe and both restored access modes observed.

The **m4-stage-report** artifact summarizes the results and links each
receipt to its job and artifact name. Keep the original artifacts for audit.
A stage downloads its contract reports without the separate Docker build
records, following the [Buildx artifact guidance](https://github.com/docker/build-push-action#summaries).
A missing or skipped required run, different source, failed contract, or
unconfirmed cleanup makes the stage fail. Older component results can
help interpret a failure but do not count toward this same-commit stage.

This stage does not establish M5 Kubernetes behavior or M6 installation,
upgrade and release acceptance. See the [roadmap](roadmap.md).
