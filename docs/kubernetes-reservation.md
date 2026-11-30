# Kubernetes Pod reservation

The internal `goldenhoop-kubernetes` crate implements one reconciliation
of a namespaced `PodAllocation`. Install the CRD from `allocation_crd()`
with its immutable intent and status subresource. The controller config
pins the installation, namespace UID and allowed RuntimeClass UIDs. A
dedicated namespace must restrict writes to allocations, their status and
their Pods to the GoldenHoop controller and trusted administrators.

The controller adds its finalizer and records `dispatching` using the
allocation's resource version before attempting a single Pod create. A
restarted controller can recover a Pod matching the original allocation
owner, generation and gated specification. If the outcome is unknown and
there is no matching Pod to observe, the finalizer stays and the controller
does not send another create.

Pods have a scheduling gate, a pinned image digest, an explicitly approved
gVisor or Kata RuntimeClass, CPU and memory limits, and restricted security
settings. The controller cannot remove the gate. When an allocation expires
or is deleted, it requests deletion with the original Pod UID and resource
version. It completes object collection only after a fresh API read confirms
the original UID is absent. A same-name replacement remains untouched.

This is an API object reservation and collection contract. Continuous
operator reconciliation, runtime and network readiness, Pod execution,
node VM provisioning and physical cleanup still require their own
implementation and real cluster checks.

The [fixture evidence](evidence/m5-kubernetes-reservation-kind.json) came
from the Kubernetes scheduler and API server in a disposable
[kind v0.33.0 cluster](https://github.com/kubernetes-sigs/kind/releases/tag/v0.33.0).
To reproduce the fixture, use a fresh cluster named `gh-m5-res-<unique>`,
give kind an explicit kubeconfig path, and run the following from the
repository root with that path and the matching context:

```powershell
$env:GH_KIND_FIXTURE_KUBECONFIG = '<disposable kubeconfig path>'
$env:GH_KIND_FIXTURE_CONTEXT = 'kind-gh-m5-res-<unique>'
cargo test -p goldenhoop-kubernetes real_api_preserves_original_reservation_and_collects_only_owned_uid -- --ignored --nocapture
```

Delete the fixture cluster and its dedicated kubeconfig afterward,
including after a failed test. The fixture's RuntimeClass is a scheduling
input; it does not require an installed gVisor runtime.
