# Kubernetes placement for Firecracker

[简体中文](kubernetes-firecracker.zh-CN.md)

Kubernetes chooses the node. The Firecracker manager on that node owns
the guest, its resources and its absolute expiry. This follows the split
between scheduling and node-local VM management in
[KubeVirt's architecture](https://kubevirt.io/user-guide/architecture/architecture/)
and the separation between orchestration and the VM handle in
[firecracker-containerd](https://github.com/firecracker-microvm/firecracker-containerd/blob/main/docs/architecture.md).
GoldenHoop reuses its own jailed Firecracker manager and guest agent.

The private placement code builds a restricted reservation Pod with the
host CPU and memory charge, including runtime overhead. The Pod runs an
administrator-pinned inert image. It has no guest input, host mount,
service account token or privilege. Required node affinity selects only
registered Node names in the configured pool. Set the pool label as a
cluster administrator with the [Node authorizer and NodeRestriction
enabled](https://kubernetes.io/docs/concepts/scheduling-eviction/assign-pod-node/#node-isolation-restriction).

The placement reader requires the original namespace and Pod UIDs, the
requested host resources, a scheduled and ready reservation, and the
registered Node UID and boot ID. A pending Pod supplies no placement. The
configuration must protect Pod creation and binding through RBAC. The
receipt is an observation for the local worker to recheck before dispatch.

The [real scheduler fixture](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-firecracker-placement-kind.json)
uses a new two-node kind cluster named `gh-m5-vm-<unique>` with a dedicated
kubeconfig and a digest-pinned image present on both nodes. Set
`GH_VM_FIXTURE_CONTEXT` to `kind-gh-m5-vm-<unique>`,
`GH_VM_FIXTURE_KUBECONFIG` to the kubeconfig path, and
`GH_VM_FIXTURE_HOLDER_IMAGE` to the preloaded digest reference, then run:

    cargo test -p goldenhoop-kubernetes --lib real_kind_places_only_on_the_registered_node -- --ignored --nocapture

The fixture temporarily changes scheduling on both nodes and creates a
namespace. Delete the owned cluster and kubeconfig after either result.

With the private `node-firecracker` feature, install
`crates/kubernetes/src/node_vm/native/journal-v1.sql` on the scoped,
writable PostgreSQL database. The journal commits the first original
placement and one stable submission identity before the node may start.
It also pins the node's native manager configuration and private data
directory identity. The worker checks the current reservation and its
local Linux boot ID and actual KVM before forwarding the fixed-image
request. The existing jailer manager applies its host quotas and owns the
guest's absolute lifetime.

The controller commits the requested image, resources and absolute
deadline before claiming one Kubernetes Pod create. A retry observes the
deterministic submission name and validates its held Pod shape. After
the original UID is recorded, a Pod with the same name and a different
UID cannot bind. This uses the distinction between names and object
instances in [Kubernetes object identity](https://kubernetes.io/docs/concepts/overview/working-with-objects/names/).
The stable request ID and unchanged absolute expiry follow the same
lifecycle principle as the
[OpenSandbox Fast Sandbox integration](https://github.com/opensandbox-group/fast-sandbox/blob/master/docs/guides/opensandbox-integration.md).
Use a dedicated namespace where only the trusted, scoped writer can
create these reservations.

Cancellation and initial native binding share the same database lock.
Cancellation before the create grant withdraws the request. After a
grant, an unobserved Pod remains unsettled. If the granted create arrives
after cancellation, reconciliation releases the exact held Pod without
creating a native boot record. If binding committed first, the controller
requires the native collection receipt before releasing that Pod.

The [real reservation recovery fixture](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-firecracker-create-kind.json)
runs against the same two-node kind setup and a disposable PostgreSQL
database named `goldenhoop_fixture` on loopback. Set
`GH_VM_FIXTURE_DATABASE_FILE` to a private file containing that fixture's
URL, in addition to the cluster variables above, then run:

    cargo test -p goldenhoop-kubernetes --features node-firecracker --lib real_kind_firecracker_reservation_recovers_lost_post -- --ignored --nocapture

This fixture verifies actual Kubernetes placement records and journal
recovery without starting a VM.

The original node can recover a boot whose reply was lost using that same
submission. The approach preserves native ownership by UID, as
[KubeVirt's node reconciliation](https://github.com/kubevirt/kubevirt/blob/main/pkg/virt-handler/vm.go)
does when an identical object name appears with a different UID.
The private node service requires mutual TLS. The controller resolves the
destination from the original journal, then verifies the registered
node's DNS name and exact certificate. The node verifies the controller's
certificate pin and checks the original placement again. The service
accepts a fixed lifecycle and guest RPC protocol. Credentials stay on the
trusted node and controller.

Build the node listener with
`cargo build -p goldenhoop-kubernetes --features node-firecracker --bin goldenhoop-kube-firecracker-node`.
Run it on the registered Linux node with its fixed Firecracker config,
the original node name and UID, the matching scope, a read-only kubeconfig
and its TLS material. The key and PostgreSQL URL files must be private
and root-owned; the URL requires certificate and hostname verification
for a remote database.

Collection after a stop decision does not depend on finding a live Pod.
The manager confirms the original journal and physical absence, or
durably fences the original submission under the same launch mutex before
reporting that it never started. PostgreSQL stores that receipt before
the boot is closed. Neither pathway authorizes placement on another node.

The reservation Pod carries a GoldenHoop finalizer. The controller may
remove that finalizer only after the original native receipt is durable.
The API write uses the original Pod UID and current resource version.
Release is complete after a fresh API read establishes the original UID
is gone. A same-name replacement is left untouched.

The `kubernetes-firecracker` case in [CI acceptance](development/verification.md#what-acceptance-covers)
exercises the scheduler, PostgreSQL journal, local KVM, guest command and
files, original native process recovery and explicit/TTL collection.
The [source-verified run](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-firecracker-46597135198.json)
passed on `7854a60`, including collection of the original native resources,
kind cluster and fixture backends.

## Public worker

Build `goldenhoopd` with the `kubernetes` feature on Linux x86-64.
Run the API and worker with the same PostgreSQL metadata configuration.
Set `--runtime kubernetes --kubernetes-config` on the worker and use
a configuration with absolute paths:

```json
{
  "isolation": "firecracker",
  "scope": "/etc/goldenhoop/firecracker-scope.json",
  "writerKubeconfig": "/etc/goldenhoop/reservation-writer.conf",
  "readerKubeconfig": "/etc/goldenhoop/node-reader.conf",
  "journalUrlFile": "/etc/goldenhoop/private/journal.url",
  "routes": "/etc/goldenhoop/firecracker-nodes.json",
  "nodeCa": "/etc/goldenhoop/nodes-ca.pem",
  "certificate": "/etc/goldenhoop/worker.pem",
  "key": "/etc/goldenhoop/private/worker.key",
  "image": "sha256:<fixed root disk digest>",
  "maxResources": {"cpu_millis": 1000, "memory_bytes": 402653184, "pids": 128},
  "maxTtlSeconds": 480
}
```

Install the journal SQL before starting either worker. The scope's
`installation` must match the worker's metadata installation UUID.
The scope pins `namespace`, `namespaceUid`, `pool`, the digest-pinned
`reservationImage`, and `eligibleNodes` (node name to UID). The route
file is an array of `node`, `address`, `tlsName` and `certificateSha256`
records, with one entry for each eligible node. Use the same fixed image
and limits supported by the registered native managers.

Use different Kubernetes credentials against the same TLS API server.
The writer needs `get` for the original namespace and `get`, `create`,
`delete` and `patch` for Pods in it. Give the reader only `get` for
that namespace, its Pods and the registered Nodes. Drain original
workloads before changing profile, scope or node identity.

The worker records a reservation before it requests scheduling. It
reports `kubernetes-firecracker` available after a private guest ping
and confirmed collection of the probe. Public create uses the pinned
image, integral MiB limits and an immutable expiry. Restart recovers
the original reservation and native VM. Delete and TTL collection must
close the native boot and observe the original Pod UID absent. Even
when cancellation precedes reservation creation, it commits a fence
that a delayed first prepare cannot pass.

The profile provides commands, files and a guest without a network
interface other than loopback. Artifacts require a verified backing
store. It currently does not provide network policy changes, warm
pools, VM snapshots or managed volumes. The
`kubernetes-firecracker-public` case in [CI acceptance](development/verification.md#what-acceptance-covers)
exercises this configuration with API and worker restarts, object
retention, the guest's network boundary, and real cleanup. Its
[source-verified run](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-firecracker-public-46600573336.json)
passed on `bd3a8bf`, including original VM recovery without command replay,
artifact retention, and explicit and TTL cleanup. The
[combined M5 gate](development/verification.md#retained-acceptance-by-milestone) must also pass before merging.
