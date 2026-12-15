# Kubernetes Pod reservation

[简体中文](kubernetes-reservation.zh-CN.md)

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

The controller also requires the dedicated namespace to contain exactly one
NetworkPolicy: the generated `goldenhoop-default-deny`, with an empty Pod
selector and no ingress or egress grants. Kubernetes policies are additive,
so an extra policy or any widening of the baseline leaves an allocation
undispatched. The operator can list policies in its own namespace and cannot
write them. Existing object collection does not depend on policy discovery.

Pods have a scheduling gate, a pinned image digest, an explicitly approved
gVisor or Kata RuntimeClass, CPU and memory limits, and restricted security
settings. The Kata reservation uses the exact `kata-qemu-runtime-rs`
handler pinned to the RuntimeClass identity. That reservation keeps its gate.
An immutable `spec.activate` of `true` requests release for the selected
gVisor loopback class.

To prepare a node for the disconnected Kata configuration, choose a
separate, non-overlapping IPv4 subnet for that node. Generate its CNI
configuration with `goldenhoop-kube-operator kata-detached-cni --subnet <cidr>`.
The command accepts canonical IPv4 prefixes from /16 through /29 in private
or benchmarking ranges. Install the generated conflist under
`/etc/cni/goldenhoop-kata-detached`, with the CNI `dummy` and `host-local`
plugins installed on the trusted node. Point only the
`kata-qemu-runtime-rs` containerd handler's `cni_conf_dir` to that
directory, select one configuration, and set `internetworking_model = "none"`
in Kata runtime-rs's `[runtime]` configuration. The dummy link provides
containerd's Pod address without an external peer; the pinned Kata
runtime leaves the guest's NIC detached. The configuration generator
does not remove the Kata reservation's scheduling gate.

The trusted node can separately authorize a pending Kata Pod created
with the approved `goldenhoop-kata-start-guard` init image. The init runs
`/goldenhoop-kube-guard kata-hold` with no mounts or credentials, and
does not exit until the node verifies the original Pod, Kata VM and
disconnected network. The local `goldenhoop-kube-node-route
authorize-kata-start` command targets only that original init. Its
acknowledgment records authorization; a fresh report of the original
init completion and workload status is needed to confirm startup.
If an acknowledgment is unavailable, first inspect that Pod's
state. The public Operator does not yet schedule or authorize Kata
workloads using this path.

The controller records `Releasing` with the original Pod UID before requesting
release. It rechecks the RuntimeClass and namespace network policy, confirms
admission with dry runs, and removes the gate only by patching the observed Pod
UID and resource version. Admission requires the installation's service account,
the pinned guard, and a release receipt equal to that Pod's UID. The workload
and guard container specifications cannot change after reservation.

A new controller can observe the same Pod and its release receipt and finish
recording `Released`. This phase records gate removal; the init container and
workload still have their own Kubernetes states. When the allocation expires
or is deleted, the controller requests deletion with the original Pod UID and
resource version. It completes object collection after a fresh API read
confirms the original UID is absent. A same-name replacement remains untouched.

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
| `node-reader-rbac --scope scope.json` | Print the read-only Kubernetes identity for a trusted node executor. |
| `admission --scope scope.json` | Print the required reservation admission policy and binding. |
| `network-policy --scope scope.json` | Print the namespace-wide default-deny NetworkPolicy. |
| `run --scope scope.json` | Run the controller with its in-cluster identity. |

The scope file contains `namespace`, `namespaceUid`, `installationId`,
and a `runtimeClasses` map from approved class names to API object UIDs.
A cluster administrator installs the generated manifests for a dedicated
namespace. The [admission policy](https://kubernetes.io/docs/reference/access-authn-authz/validating-admission-policy/)
checks Pod creation and updates in that namespace. It requires gated creation,
protects the RuntimeClass and owner binding, and restricts release.
The controller separately reads and checks the actual namespace UID.
Keep policy administration and direct Pod binding restricted to trusted
cluster components.

The optional `gvisorLoopback` field in the scope selects a single class
from `runtimeClasses`. Its `runtimeClass` must use the exact
`runsc-loopback` handler. Its `guardImage` is the digest of the trusted
image built with `images/kubernetes-guard/Dockerfile`. A matching
`PodAllocation` pins that image in `spec.loopbackGuardImage`. The controller
refuses a new reservation if the digest or handler differs. Each reserved
Pod carries the exact restricted init container; existing allocations keep
their original digest for identity and collection.

Install the deny policy only in the dedicated workload namespace, separate
from the operator and any other services that require connectivity. The
[Kubernetes NetworkPolicy contract](https://kubernetes.io/docs/concepts/services-networking/network-policies/)
does not attest when a new Pod is protected or cover every form of node
traffic. API readback by itself cannot authorize gate release. For gVisor,
the [OpenSandbox secure runtime guide](https://github.com/opensandbox-group/OpenSandbox/blob/main/docs/guides/secure-container.md)
also points to CNI enforcement rather than relying on NAT inside the Pod.

The operator's service account is named
`goldenhoop-reservations-<installation UUID without hyphens>`. The
running account can watch allocations and their Pods, write allocation
status and finalizers, and create and delete Pods in that namespace. Its
cluster permissions allow reads only of the configured namespace and
RuntimeClass names. Only a loopback scope grants Pod patch permissions, and the
admission rule restricts the effect to the original guarded reservation. The
account has no Secret access or Pod binding permissions. An external operator can be given an explicit
`--kubeconfig`; it does not infer another identity if in-cluster
credentials are absent.

This controller can release an explicitly requested loopback workload and
collect its API object. Expiration is evaluated against the absolute time by the
controller, including after a restart. Network grants, Kata and node VM
execution, and node-loss cleanup have separate gates.

The [fixture evidence](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-reservation-kind.json) came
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

The [watch and RBAC evidence](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-operator-kind.json)
uses the same fixture. It installs the generated permissions and runs the
controller as its own service account, then checks startup recovery,
watch dispatch, deadline cleanup, and denied access.

The [admission evidence](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-admission-kind.json)
records real API denial of gate and identity changes, refusal to dispatch
without the policy, and the existing lifecycle tests under active
admission.

The separate `tests/kubernetes_runtime_policy_contract.py` fixture runs a
trusted TCP probe under gVisor and a trusted peer in another namespace. It
requires actual containerd runtime evidence by Pod UID and checks both TCP
directions before and after policy convergence. Reproduce it in a disposable
single-node `gh-m5-res-*` cluster with a policy-capable CNI. Install the
verified [gVisor release archive](https://gvisor.dev/docs/user_guide/install/)
with its `gvisor-bin` directory beside `runsc`. Configure the `runsc` CRI
handler inside the test node, then load a
trusted local Python 3 image, for example `goldenhoop-network-fixture:test`
built from `tests/fixtures/network.Dockerfile`. Run the script with the
cluster's explicit `--kubeconfig` and `--context`, the built `--operator`,
and the preloaded `--image`. Delete that fixture cluster on success or
failure. The result covers the observed Pod TCP paths after convergence;
it does not prove startup enforcement or general workload activation.

For the loopback fixture, configure a dedicated runsc shim using
[containerd's `ConfigPath` option](https://gvisor.dev/docs/user_guide/containerd/configuration/).
Check the [containerd configuration version](https://github.com/containerd/containerd/blob/v2.3.4/docs/cri/config.md#config-versions)
in the node image before choosing the CRI table. The pinned kind image
ships a version 2 file with containerd 2.x. Restart containerd after
editing the file and confirm the active handler with `crictl info`.
Use `network = "none"` and `gvisor-marker-file = "true"` in its
`[runsc_config]`, and register the handler as `runsc-loopback`. Keep the
node runtime configuration under administrator control and do not forward
user overrides for these flags. The trusted init process requires the
gVisor marker and a network device list containing only `lo`.
[Kubernetes runs the init container to completion](https://kubernetes.io/docs/concepts/workloads/pods/init-containers/)
before it starts the workload. A namespace-level default-deny policy is
still required for managed reservations.

Reproduce the [startup evidence](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-loopback-kind.json)
in a disposable `gh-m5-res-loop-*` kind cluster. Load the trusted guard
image so the node can resolve its exact OCI digest. Configure a separate
ordinary `runsc` handler with the gVisor marker enabled for the negative
control and use the fixture's standard runc default. Set
`GH_KIND_LOOPBACK_GUARD_IMAGE` to the guard digest reference and run the
real reservation fixture above. Save the JSON after
`goldenhoop-loopback-init=` from its output and pass it via `--guard-json`
to `tests/kubernetes_loopback_startup_contract.py`. Also pass the explicit
kubeconfig and context, the fixture's `--runtime-class gh-reservation-gvisor`
and the preloaded `--image` used for the trusted TCP probes. Delete the
fixture cluster and its access files after either outcome.

The managed activation extension of the same Rust fixture uses the preloaded
image built from `tests/fixtures/kubernetes-activation.Dockerfile`. Set
`GH_KIND_ACTIVATION_WORKLOAD_IMAGE` to that image's digest alongside
`GH_KIND_LOOPBACK_GUARD_IMAGE`. The fixture uses the generated operator service
account to release the Pod, witnesses traffic over loopback from its workload,
and checks the original container identity before and after restarting the
controller. It also checks the original CRI sandbox and container after TTL
collection on the reachable test node.

On the trusted Linux node, an administrator can execute one bounded argv with
`goldenhoop-kube-node-exec`. The request supplies the original Pod UID issued
by the allocation, and the executor reads the allocation and Pod twice around
its local containerd checks. It requires a released allocation, the original
guard completed, and the local running container and CRI sandbox to match that
Pod UID, namespace, and the `runsc-loopback` handler. A Kubernetes object name
alone is insufficient to authorize execution.

```sh
goldenhoop-kube-node-exec --scope scope.json --kubeconfig reader-kubeconfig \
  --node node-name --allocation ghp-<sandbox-id-without-hyphens> \
  --pod-uid <original-Pod-UID> --timeout-seconds 10 -- /usr/bin/id
```

Use the scoped read-only account from `node-reader-rbac` for those lookups.
The executor alone can access the local containerd socket. Do not place the
socket or this Kubernetes credential inside any workload. The execution uses
[CRI `ExecSync`](https://github.com/kubernetes/kubernetes/blob/v1.36.4/staging/src/k8s.io/cri-api/pkg/apis/runtime/v1/api.proto)
with the full native container ID. A confirmed result includes `exitCode`,
`stdoutBase64` and `stderrBase64`; the CLI can return that result even when
the workload exit code is nonzero. Supported commands use 1–120 seconds
and at most 1 MiB of output. A runtime failure or deadline without a response
leaves the result unconfirmed, and the executor does not replay the command.
This is a node interface; the public Gateway and streaming contract have
their own acceptance work.

To exercise it in the same disposable fixture, build the binary for Linux and
install it into the kind control-plane **node**. Set `GH_KIND_NODE_EXEC_BINARY`
to its path inside that node along with the activation fixture settings. The
test creates a short-lived read-only credential inside the control node, then
checks its denied API operations and executes against the released Pod.

## Private node routing

`goldenhoop-kube-node-route` connects a trusted control process to an
administrator-managed Linux node. Both sides use the scoped reader identity
and the original installation scope. The router looks up the released Pod
by UID, then uses its observed node from an administrator-owned registry.
It does not use a Pod address, annotation or caller-provided destination.

The internal Tonic connection requires mutual TLS. The control process
checks the expected node's CA, DNS name and leaf certificate SHA-256.
The worker validates the control certificate's CA and requires its leaf
fingerprint in its own allowlist. Use separate private trust roots for the
two roles and distinct node certificates. The worker binds the request to
its own node name, installation, namespace UID, Pod UID and the full native
container ID observed by the control process. Any mismatch is rejected
before CRI dispatch.

The router's registry is a JSON array, for example:

```json
[
  {
    "node": "worker-1",
    "address": "192.0.2.10:38463",
    "tlsName": "worker-1.internal.example",
    "certificateSha256": "<64 hexadecimal characters of the DER leaf certificate hash>"
  }
]
```

Keep the server key, controller key, kubeconfig and containerd socket in the
trusted processes. Bind the worker on a private infrastructure interface.
Configure the registry independently of workload input and restart the
router/worker with revised trust during certificate rotation. The worker can
accept an overlap of authorized controller leaf fingerprints during rotation.

```sh
goldenhoop-kube-node-route --scope scope.json --kubeconfig reader.conf serve \
  --node worker-1 --listen 192.0.2.10:38463 --controller-ca controllers-ca.pem \
  --controller-certificate-sha256 <controller-leaf-sha256> \
  --certificate worker-1.pem --key worker-1.key

goldenhoop-kube-node-route --scope scope.json --kubeconfig reader.conf exec \
  --routes nodes.json --node-ca nodes-ca.pem --certificate controller.pem \
  --key controller.key --allocation ghp-<sandbox-id-without-hyphens> \
  --pod-uid <original-Pod-UID> --timeout-seconds 10 -- /usr/bin/id
```

A confirmed result retains the native exit code and separate output bytes.
A missing or unregistered route has no fallback. Losing a reply after
dispatch leaves the result unconfirmed; the router never replays it.
This internal unary contract does not establish the public Gateway,
resumable events or disconnected execution recovery.

### Supervised agent transport

The private route also carries the existing `AgentRequest` and `AgentReply`
protocol for a reservation created with `supervised_agent` and
`confirm_native_exit`. Set `agentImage` in the installation scope to the
administrator-approved image digest, using a GoldenHoop agent image
that contains `/usr/local/bin/goldenhoop-agent`. The operator rejects any
other image for this mode. Configure a dedicated namespace with the
[Kubernetes Baseline Pod Security policy](https://kubernetes.io/docs/concepts/security/pod-security-standards/#baseline)
and the GoldenHoop admission policy. The ordinary non-root reservations
still use the original projection. The supervisor needs six guest
capabilities to own the workspace and change the identity of its children;
user commands run as UID and GID 1000. The root filesystem is read-only,
and the three writable mounts are bounded memory-backed `emptyDir` volumes.
The loopback proof, credential-free Pod, and native exit hold still apply.

Keep containerd's CRI streaming listener on the trusted node's IPv4
loopback interface. The worker checks the original Pod, container ID and
recorded runtime identity before and after it reserves one CRI exec token.
It uses the token only for the fixed agent `rpc` command and sends the
request on stdin. It accepts a typed reply only after the
[CRI v4 stream sends success](https://github.com/kubernetes/cri-streaming/blob/v0.36.4/pkg/streaming/remotecommand/exec.go#L43-L68).
A missing terminal result leaves the outcome unknown. There is no
automatic replay, Pod network endpoint, or raw supervisor exec.

For a supervised reservation with `hostTaskLimit`, the trusted node worker
also checks the original Sentry's cgroup before obtaining an exec token and
again before opening it. It derives placement from the CRI process and
requires the systemd Pod slice and containerd scope to match the original
Pod UID and sandbox ID. It checks `pids.max`, CPU quota and memory against the
immutable request. A missing controller, unlimited or mismatched limit, or
changed cgroup refuses the request before agent dispatch. The PID budget
counts host tasks, including runtime and supervisor overhead.

Use Linux cgroup v2 and systemd-managed Pod cgroups. Set
`podPidsLimit` on each trusted kubelet to the configured per-Pod value;
[Kubernetes sets that limit at the node](https://kubernetes.io/docs/concepts/policy/pid-limiting/).
The worker must see the host PID and cgroup namespaces. The exact checks
apply to reservations declaring the host task limit. Native identity and
exit collection remain independent of the task limit so they still work
when execution is refused.

```sh
goldenhoop-kube-node-route --scope scope.json --kubeconfig reader.conf agent-rpc \
  --routes nodes.json --node-ca nodes-ca.pem --certificate controller.pem \
  --key controller.key --allocation ghp-<sandbox-id-without-hyphens> \
  --pod-uid <original-Pod-UID> < request.json
```

For a released supervised Kata allocation on Linux x86-64, add `--kata`.
The controller and node match the original certificate pin, Pod UID and
recorded workload container. Before using the one-time stream, the node
also rechecks the original QEMU and shim process identities. The route
accepts ping, ordinary commands and their events, and workspace files.
Sessions and code contexts are outside this Kata contract. This private
route has a native hardware gate and does not publish a public Kata profile.

The architecture uses the same split as
[OpenSandbox's in-sandbox execution daemon](https://github.com/opensandbox-group/OpenSandbox/blob/main/docs/architecture/data-plane/execd.md):
lifecycle remains with the controller and execution state stays with the
agent. This route uses CRI stdin instead of an HTTP port on the Pod. It is
private; public Gateway registration is a separate step.

The operator records the scheduled node of the original released Pod in
allocation status and retains it in the API collection receipt. You can
ask that node for read-only inventory while the receipt is available:

```sh
goldenhoop-kube-node-route --scope scope.json --kubeconfig reader.conf observe \
  --routes nodes.json --node-ca nodes-ca.pem --certificate controller.pem \
  --key controller.key --allocation ghp-<sandbox-id-without-hyphens> \
  --pod-uid <original-Pod-UID>
```

Both the router and worker check the scoped allocation and original Pod
UID. The worker reads the containerd CRI sandbox and container inventories
using that UID, checks the returned identity fields, and reports ready
sandboxes and running containers alongside the total records. The totals
can include retired runtime metadata after kubelet stops the workload.
An unreachable node, a missing placement or an acknowledged and removed
receipt produces an error. The two reads are separate samples. They
provide neither a process exit code nor a fence against a later kubelet
start, so a sample with zero running entries cannot authorize marking
cleanup complete or reusing the allocation name.

To reproduce the two-node extension of the real fixture, use a disposable
`gh-m5-route-*` kind cluster with a control-plane node and one worker.
Cordon the worker and remove the control-plane `NoSchedule` taint in this
fixture. This leaves the control-plane node eligible to host the guarded Pod
while the other node sends the controller requests.
Install the node route binary at the same path on both nodes, and set
`GH_KIND_NODE_ROUTE_BINARY`, `GH_KIND_NODE_ROUTE_PRIMARY_IP` and
`GH_KIND_NODE_ROUTE_SECONDARY_IP` in addition to the local executor fixture
settings above. The test creates temporary CA and leaf keys, sends the
requests from the worker node, and checks forbidden dispatches in the
original Pod. It also compares native inventory before and after TTL,
checks that a same-name replacement is untouched, and closes the original
listener to verify that connection loss does not produce a sample. The
fixture listeners, test kubeconfigs and keys are scoped
to these two nodes. Delete the kind cluster after either outcome.

## Control-plane allocation intents

A control process can use the Rust `ControlReservations` interface to request
a guarded gVisor Pod. Install the admission policy from
`goldenhoop-kube-operator control-admission --scope scope.json` before the
writer's permissions from `control-rbac --scope scope.json`. Keep the writer,
operator and node reader on distinct service accounts. The writer can read
and modify scoped allocation objects, with admission limiting its writes.
It cannot read workload Pods or Secrets, change status, bind Pods, or use
`pods/exec`. The operator owns the actual Pod mutations.

Prepare a pinned request with `prepare` and keep the resulting
`AllocationIntent` in the control store. Record the decision to dispatch
before calling `submit_once`. The submission uses a deterministic name
and an immutable intent with its own submission ID. If the write response
is lost, `recover` reads that same intent and returns an observation only
for matching contents. A missing object leaves the submission unresolved.
Never turn a missing write result into another create. Once the allocation's
Kubernetes UID is observed, persist its `AllocationReceipt` and pass it to
`observe` and `request_collection`.

The delete request includes the original UID and its fresh resource version.
It leaves the original allocation in a terminating state while the operator
collects the owned Pod. The initial object keeps a separate receipt finalizer.
After the operator removes its own finalizer, the control process can record
`podObjectCollected` and call `acknowledge_api_collection`. Admission only
permits the writer to remove this hold on a terminating, collected object.
A copied spec under the same name cannot be modified using the old receipt.

The retained API observation confirms collection of the Pod object. A control
process must also obtain the required runtime evidence before reporting
node cleanup. An unreachable node, a lost acknowledgement or disappearance
of an object alone does not prove that workload processes stopped.

### Native exit confirmation

For a new guarded gVisor reservation, set `ReservationRequest.confirm_native_exit`
to retain the original Pod until termination can be confirmed. Install the
updated CRD and admission policy first. Use the Linux operator with
`run --exit-routes exit-routes.json`. The JSON contains `routes` (the same
entries as the node registry above) and paths `nodeCa`, `certificate` and
`key`. Keep these files on the trusted operator. Provide a pinned worker for
every eligible node; a missing or unreachable worker leaves the operation
pending. An operator without this configuration cannot provision a
reservation that requires native exit confirmation.

The Pod holds its own finalizer while kubelet handles deletion. Kubernetes
[does not bind an already deleting Pod](https://github.com/kubernetes/kubernetes/blob/v1.36.4/pkg/registry/core/pod/storage/storage.go#L210-L218),
so a fresh observation of the original unbound deleting Pod can yield a
receipt with no native exit record. For a scheduled Pod, the operator
first tries to record the original running container through the worker.
This binds the Pod UID and native container ID to the worker certificate
and a runtime instance identified by the node boot ID and its containerd
socket. On deletion the worker verifies the terminal Pod UID, revision and
container ID, and confirms that the same runtime has no nonterminal CRI
entries. That observation can still succeed after kubelet collects the
stopped CRI entry. When a live binding was never recorded, the worker
instead needs the retained native record with the exact exit code and
finish time, the stopped gVisor sandbox, and no nonterminal CRI entries.
The operator persists the receipt before it removes the Pod hold.
After a restart it can finish the conditional removal using the saved
receipt. The control writer still acknowledges the separate API collection
receipt only after the original Pod has left the API.

This follows the distinction between accepting deletion and finishing
cleanup used by [OpenSandbox's BatchSandbox controller](https://github.com/opensandbox-group/OpenSandbox/pull/2154).
If both the live binding and the stopped record are missing, the operation
waits. A changed node boot, containerd socket or worker leaf certificate
also prevents closing a previously bound workload from a new runtime's
inventory. An exit receipt confirms the original workload exited. The
name fence remains in the durable journal because node files, mounts
and provider records require their own cleanup evidence.

To exercise the control path, set `GH_KIND_CONTROL_WORKLOAD_IMAGE` to the
pinned activation workload image in the disposable reservation fixture.
The fixture starts the actual guarded workload, stops the operator while
requesting deletion, restarts it, then verifies both the API receipt and the
original native sandbox and container state on the reachable node. It checks
receipt removal and stale UID rejection against a same-name replacement.

For the focused native exit fixture, use a disposable single-node
`gh-m5-res-*` kind cluster with the gVisor loopback handler. Set
`GH_KIND_NATIVE_EXIT_IMAGE` to the pinned activation workload image,
set `GH_KIND_NODE_ROUTE_BINARY` and `GH_KIND_EXIT_OPERATOR_BINARY` to
`/usr/local/bin/goldenhoop-kube-node-route` and
`/usr/local/bin/goldenhoop-kube-operator`, and install those binaries on
the test node. Pass the explicit fixture kubeconfig, context, and guard
image to the ignored reservation test. It binds the actual running
container, stops and restarts the operator while the worker is unreachable,
observes kubelet reclaim the original CRI record, then brings back the
authenticated worker and checks the retained exit receipt.
Alternatively set `GH_KIND_SUPERVISED_AGENT_IMAGE` to a digest that contains
the built Rust agent. The same focused test additionally checks a binary
file across multiple CRI frames and retains a command's status and events
across separate connections.

## PostgreSQL dispatch journal

The optional `postgres` build feature adds `DurableReservations`. Install
the versioned `ALLOCATION_JOURNAL_SCHEMA` in the control database before
starting the control process. Use a writable PostgreSQL server with
`fsync` enabled and an administrator configured SQLx pool with verified
TLS for remote connections. Give the runtime database role SELECT, INSERT,
and UPDATE on both journal tables; schema installation is an administrative
step. Before updating an existing installation, stop the old journal
writers and apply the current SQL so all writers use the same gate.

`prepare` stores the exact intent and absolute expiry. For the same sandbox
and generation, changed parameters are rejected. The database records
a single create decision before a Kubernetes request may be sent. A
controller arriving after that decision can only recover the original
submission by observation. If no original is visible, keep the decision
unresolved and keep its name fenced. Explicit stop before a decision
withdraws it without creating anything. A stop after an unresolved
decision remains pending and does not permit another submission.

`fence_collection` can close a generation before its intent even exists.
Preparation and closure lock the same PostgreSQL key before writing the
intent or recording cancellation. A successfully committed empty closure
prevents a late preparation and is safe to recover after reconnect. If
preparation won instead, closure withdraws its undispatched intent or
retains the original dispatch decision for reconciliation.

`request_collection` stores the stop decision before the controller can
send an API delete. `reconcile` stores the exact collection observation
and original UID before acknowledging the Kubernetes receipt. A fresh
controller can finish that acknowledgement from the database. The
acknowledged row retains the collection observation and continues to
fence the name because API collection does not prove node process exit.
Writes that authorize or confirm effects use their own synchronous commit
even if the connection's session default is asynchronous.

A Kubernetes revision conflict leaves the recorded decision in place.
The next reconciliation uses the same UID and a fresh resource version.
An uncertain reply is retained as an error and does not authorize another
create or count as collection evidence.

For the disposable kind test, enable `--features postgres` and set
`GH_KIND_POSTGRES_FIXTURE_URL` to the loopback PostgreSQL fixture in
addition to `GH_KIND_CONTROL_WORKLOAD_IMAGE` and the normal kind settings.
The fixture compares two independent pools and reconnects after
discarding a real API response and after storing collection. The journal
owns native dispatch and collection, while the public API still stores
sandbox operations and execution records in its existing SQLite store.

The standalone `real_postgres_fences_unopened_generation` test uses the same
loopback PostgreSQL fixture and covers cancellation before preparation,
concurrent writes through separate pools, and rejection after reconnect.
To exercise the cgroup check, set `GH_KIND_SUPERVISED_TASK_LIMIT=256` on a
disposable kind fixture with kubelet `podPidsLimit: 256`. The supervised
Agent test compares the three native limits, temporarily widens its own
Pod's PID limit, verifies refusal, restores the limit, and confirms that
the original workload is reachable again.

## Public gVisor profile

Build the Linux worker with
`cargo build --locked -p goldenhoop-control --features kubernetes`. Start
the usual `goldenhoopd api` and point a single worker at the same public
database:

```sh
goldenhoopd --database /var/lib/goldenhoop/control.sqlite worker \
  --runtime kubernetes --kubernetes-config /etc/goldenhoop/kubernetes.json
```

The configuration uses absolute paths on the trusted worker:

```json
{
  "scope": "/etc/goldenhoop/scope.json",
  "writerKubeconfig": "/etc/goldenhoop/writer.conf",
  "readerKubeconfig": "/etc/goldenhoop/node-reader.conf",
  "journalUrlFile": "/etc/goldenhoop/private/journal.url",
  "routes": "/etc/goldenhoop/nodes.json",
  "nodeCa": "/etc/goldenhoop/nodes-ca.pem",
  "certificate": "/etc/goldenhoop/worker.pem",
  "key": "/etc/goldenhoop/private/worker.key",
  "podPidLimit": 256
}
```

Match the scope's installation UUID to the authenticated `GET /healthz`. Install the CRD,
admission, deny policy, operator, and scoped identities described above.
Use the control writer for allocation requests and the read-only identity
for placement lookup. Both kubeconfigs require the same verified TLS API
server. Give the PostgreSQL role the journal permissions and use
`sslmode=verify-full` for a remote server. Keep these files and TLS keys
outside the workload.

<a name="public-kata-profile"></a>

The control journal can also prepare a supervised Kata allocation from
the configured `kataDetached.agent` scope. The Kubernetes admission
policy checks the pinned RuntimeClass UID, guard, image and guest task
limit. Only the control writer can submit the managed allocation and
acknowledge its original collection receipt. The private route,
the control journal and public Kata availability have separate gates.

For the opt-in public Kata profile, set `"isolation": "kata"` in the
worker's Kubernetes configuration and use a scope with `kataDetached.agent`.
Omit `podPidLimit` and `managedVolumes`. A create request selects
`kubernetes-kata`, uses the scoped supervisor image, and sets `pids`
to the scoped guest task limit. Keep a separate scope for each configured
runtime; a worker refuses to switch while that journal still owns
allocations for the other profile. The worker only advertises availability
after a private guest probe and positive collection of its original VM.
The [public Kata hardware fixture](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-kata-public-46579946163.json)
uses PostgreSQL for public metadata and the reservation journal and RustFS
for artifacts. It verifies the original VM and execution after worker
session loss, retained artifact bytes, explicit deletion and absolute TTL
collection. The original native collection receipt must be acknowledged
before either sandbox deletion is reported complete.

`GET /v1/profiles` reports `kubernetes-gvisor` as available only after
startup verifies a real supervised Pod, its Agent protocol, and complete
collection of the probe. The existing command, resumable event, and file
routes use the original allocation and Pod UIDs. A live Kubernetes object
alone does not make a sandbox Running; the driver requires an Agent reply.
If a worker restarts, it recovers the original PostgreSQL reservation; if
a create grant has an unknown result, it waits for the original instead of
submitting a new create.

Use the exact configured agent digest, integral MiB memory, at least 50m
CPU, and the fixed kubelet task limit in a create request. The profile uses
loopback-only networking. There is no automatic Docker fallback. The
public API and worker can use the local SQLite database or the
[PostgreSQL metadata configuration](control.md#postgresql-metadata).
The Kubernetes reservation journal still has its own configuration.
The gVisor profile supports [batches](sandbox-batches.md) and
[warm pools](sandbox-pools.md). The
[Firecracker worker configuration](kubernetes-firecracker.md#public-worker)
uses separate node VM placement and journal identities. The
[combined M5 cluster gate](development/verification.md#retained-acceptance-by-milestone) verifies both paths.

The [Kubernetes volume provider](kubernetes-managed-volumes.md) manages
the original CSI claim and backing separately from Pod allocation.

The [public contract fixture](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m5-kubernetes-public-gateway-kind.json)
uses the same disposable kind fixture with `podPidsLimit: 256`.
Install the Linux `goldenhoopd`, operator, and node-route binaries in
`/usr/local/bin` on its control node. In that node, start a disposable
PostgreSQL service reachable on loopback and install the journal schema.
Put its URL in `/run/goldenhoop-gateway-contract/journal-url` and a test
API bearer token in `/run/goldenhoop-gateway-contract/token`. Start
`goldenhoopd --database /run/goldenhoop-gateway-contract/public.sqlite api
--bind 127.0.0.1:38182` with that token. Set `GH_KIND_GATEWAY_BINARY` to
`/usr/local/bin/goldenhoopd` and `GH_KIND_GATEWAY_INSTALLATION` to the
reported installation UUID, in addition to the supervised fixture
variables above. The Rust fixture starts the scoped Worker, Operator and
node listener, calls the public HTTP endpoints, and checks the original
Kubernetes objects. Remove the disposable cluster, PostgreSQL fixture,
and access files after either result.

To exercise the PostgreSQL control configuration, prepare a fresh single-node
kind cluster named `gh-m5-res-pg-<unique>` with the same gVisor handler,
image digests and PID limit. Use a dedicated Docker network with the same
name and the label `goldenhoop.check=<cluster>` for the cluster. Map node
port 9000 to a free host port on `127.0.0.1` for the fixture's RustFS checks.
Cache the PostgreSQL and RustFS images listed in [the control test setup](control.md#actual-test).
Build the Linux worker, operator and node route binaries, and run:

    python -B tests/kubernetes_postgres_contract.py --cluster <cluster> --kubeconfig <file> --linux-bin-dir <dir> --guard-image <digest-ref> --agent-image <digest-ref>

The runner starts the API and the disposable PostgreSQL and RustFS services.
PostgreSQL is reachable only from the test node's loopback interface. The
API, worker and reservation journal use the same fixture database. The test
ends the original worker's database session during an execution, checks
that the next worker recovers the original Pod and execution history, and
verifies removal of the retained S3 artifact and native objects. Delete the
dedicated cluster, its network and test access files after the runner exits.

To include [batches](sandbox-batches.md) and [warm pools](sandbox-pools.md),
put the Linux CLI beside the other binaries and add `--cases lifecycle`.
The batch test submits concurrent API requests, exercises the CLI,
restarts the worker after native submission, and checks original
membership, separate workspaces and exact collection. The pool test
waits for the worker lease to go stale and then claims the same original
Pod after restart, checking concurrent claims and retirement.

## Cancellation before the workload starts

A replenishing warm pool can be retired before the runtime guard finishes. For a deleting, supervised gVisor Pod without a native binding, GPU or volume mounts, the operator can record `termination.initCancelled`. The original Pod must be terminal. Its kubelet must report the current generation, failed initialization, no Pod sandbox, a failed guard and a waiting workload with no container ID, image ID, restart or prior state. The original authenticated node must also confirm an empty runtime inventory for that Pod UID. The operator persists the receipt before releasing the Pod. No exit code is inferred from the failed guard.

Upgrade the GoldenHoop PodAllocation CRD, operator and controller as a coordinated change. Review the generated CRD against the installed schema and verify its UID and resource version before applying it. Existing exit receipts remain valid. If the node cannot be reached, the generation is stale, or the workload may have run, keep the reservation until the normal closure checks succeed. Do not manually remove the finalizers.
