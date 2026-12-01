# M5 stage acceptance

Select `milestone=m5` in the existing Stage acceptance workflow on the
candidate branch. This runs the retained M4 gate and the Kubernetes
contracts against the same commit. During ordinary development, run
the affected fixtures separately.

```sh
gh workflow run stage-acceptance.yml --ref <candidate-branch> -f milestone=m5
```

The gVisor job uses one owned Kind cluster for public commands, files,
PostgreSQL worker loss, RustFS retention, batches, warm pools and TTL.
A second owned cluster verifies that the guarded gVisor profile keeps
the original CSI data across worker restart, enforces read-only mounts
and waits for original backing reclamation. They need different fixture
dependencies, so an asset failure in either job leaves the other
result independent. This follows the separation of core and runtime
fixtures in [OpenSandbox's Kind tests](https://github.com/opensandbox-group/OpenSandbox/blob/main/kubernetes/docs/E2E-TROUBLESHOOTING.md).
The storage case uses the [upstream CSI hostpath sample](https://github.com/kubernetes-csi/csi-driver-host-path/tree/v1.16.1/deploy/kubernetes-1.30/hostpath)
only inside the disposable fixture.

The Kata job checks the original QEMU VM, detached network and public
API. Firecracker checks the pinned private node route and public worker
in separate KVM jobs. A successful delete requires the original runtime
exit and collection evidence. Fixture cleanup requires independently
confirmed absence of its owned containers, volumes and network.

The final `m5-stage-report` verifies the required job outcomes, the
retained release report from the same run and attempt, and the actual
source fingerprints and runtime observations from every Kubernetes
job. A missing or skipped job, stale evidence or unconfirmed native
cleanup fails the gate. If the retained report belongs to an earlier
attempt, rerun the full stage. Archive the successful report and check
repository merge requirements before merging the tested commit.
