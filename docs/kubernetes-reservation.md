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

Before recording a new dispatch, the controller runs two admission checks
without creating an object. The API server must reject the intended Pod
without its gate under this installation's specific policy and binding.
It must then admit the gated preview with the original owner and
restricted Pod specification intact. A missing or inactive policy leaves
the allocation undispatched.

Pods have a scheduling gate, a pinned image digest, an explicitly approved
gVisor or Kata RuntimeClass, CPU and memory limits, and restricted security
settings. The controller cannot remove the gate. When an allocation expires
or is deleted, it requests deletion with the original Pod UID and resource
version. It completes object collection only after a fresh API read confirms
the original UID is absent. A same-name replacement remains untouched.

The operator lists and watches allocations in its configured namespace and
watches Pods carrying its installation label. Like the
[OpenSandbox controller](https://github.com/opensandbox-group/OpenSandbox/blob/main/docs/architecture/control-plane/operator.md),
it treats watch events as work to reconcile. Each mutation still depends
on a fresh read. Timed work uses the absolute allocation deadline even if
no resource changes. A restart can pick up deletion of a previously
recorded Pod without creating another one.

The `goldenhoop-kube-operator` binary supports these commands:

| Command | Result |
| --- | --- |
| `crd` | Print the administrative CRD manifest. |
| `rbac --scope scope.json` | Print the service account and permissions for one installation. |
| `admission --scope scope.json` | Print the required reservation admission policy and binding. |
| `run --scope scope.json` | Run the controller with its in-cluster identity. |

The scope file contains `namespace`, `namespaceUid`, `installationId`,
and a `runtimeClasses` map from approved class names to API object UIDs.
A cluster administrator installs the generated manifests for a dedicated
namespace. The [admission policy](https://kubernetes.io/docs/reference/access-authn-authz/validating-admission-policy/)
checks Pod creation and updates in that namespace. It preserves the
scheduling gate, RuntimeClass and owner binding for this installation.
The controller separately reads and checks the actual namespace UID.
Keep policy administration and direct Pod binding restricted to trusted
cluster components.

The operator's service account is named
`goldenhoop-reservations-<installation UUID without hyphens>`. The
running account can watch allocations and their Pods, write allocation
status and finalizers, and create and delete Pods in that namespace. Its
cluster permissions allow reads only of the configured namespace and
RuntimeClass names. It has no Secret access, Pod patch or binding
permissions. An external operator can be given an explicit
`--kubeconfig`; it does not infer another identity if in-cluster
credentials are absent.

This is an API object reservation and collection contract. Runtime and
network readiness, Pod execution, node VM provisioning and physical
cleanup still require their own implementation and real cluster checks.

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

The [watch and RBAC evidence](evidence/m5-kubernetes-operator-kind.json)
uses the same fixture. It installs the generated permissions and runs the
controller as its own service account, then checks startup recovery,
watch dispatch, deadline cleanup, and denied access.

The [admission evidence](evidence/m5-kubernetes-admission-kind.json)
records real API denial of gate and identity changes, refusal to dispatch
without the policy, and the existing lifecycle tests under active
admission.
