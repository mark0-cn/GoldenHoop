# Kubernetes placement for Firecracker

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

The [real scheduler fixture](evidence/m5-kubernetes-firecracker-placement-kind.json)
uses a new two-node kind cluster named `gh-m5-vm-<unique>` with a dedicated
kubeconfig and a digest-pinned image present on both nodes. Set
`GH_VM_FIXTURE_CONTEXT` to `kind-gh-m5-vm-<unique>`,
`GH_VM_FIXTURE_KUBECONFIG` to the kubeconfig path, and
`GH_VM_FIXTURE_HOLDER_IMAGE` to the preloaded digest reference, then run:

    cargo test -p goldenhoop-kubernetes --lib real_kind_places_only_on_the_registered_node -- --ignored --nocapture

The fixture temporarily changes scheduling on both nodes and creates a
namespace. Delete the owned cluster and kubeconfig after either result.

The next boundary is a journal that remembers the original reserved side
effect before sending it to the pinned node worker. The worker must
verify the original Pod, node and boot epoch, and check native capacity
before asking its local manager to start. An uncertain reply leaves the
original placement pinned for recovery. A lost or replaced Node, an
absent Pod or a failed lookup cannot report collection or authorize
starting the same generation elsewhere. The native receipt must confirm
that the original guest and its host resources are gone before ownership
can be released.

Placement alone does not publish a runtime profile. Public acceptance
requires a real Firecracker boot through the assigned node, guest command
and file round trips, worker takeover without duplicate execution, and
original VM collection after explicit deletion and TTL expiry.
