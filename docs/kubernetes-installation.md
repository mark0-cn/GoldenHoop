<a name="kubernetes-installation-foundation"></a>

# Install GoldenHoop on Kubernetes

[简体中文](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/kubernetes-installation.zh-CN.md)

Choose the step that matches your cluster. With an existing URL and token, [connect a client](clients.md).

| Current situation | Next step |
| --- | --- |
| No Kubernetes cluster | [Install K3s on one or more servers](interactive-installation.md#cluster) |
| Existing cluster needing the full gVisor service | [Choose a cluster, node and storage](interactive-installation.md#existing-cluster) |
| Add another machine to a K3s cluster | [Join a worker](interactive-installation.md#join-node) |
| Use Kata, Firecracker or individual components | [Review cluster roles](interactive-installation.md#roles), then configure the components below |
| Already installed | [Verify a real workload](#verify-the-installation) · [Troubleshoot](#troubleshoot) · [Back up and recover](#recovery) · [Remove](#remove) |

The following steps are for administrators configuring a cluster manually. Decide which nodes will run sandboxes and which services will create and clean them up. After a complete wizard installation, skip manual setup and [connect with the supplied endpoint and token](clients.md).

## Prerequisites

Choose one row. The public profile is what callers pass to `create`; the installer value selects which Kubernetes objects to render.

| Where the command runs | Public profile | Installer value | Prepare on the eligible nodes |
| --- | --- | --- | --- |
| A gVisor Pod | `kubernetes-gvisor` | `pod` | A `runsc-loopback` RuntimeClass, a trusted guard and agent image, and a fixed kubelet PID limit |
| A Pod inside a Kata VM | `kubernetes-kata` | `pod` | KVM/QEMU, the `kata-qemu-runtime-rs` RuntimeClass, detached CNI, a trusted guard and supervised guest image |
| A native Firecracker VM | `kubernetes-firecracker` | `firecracker` | A registered KVM node pool, trusted node manager, fixed guest disk and an inert reservation image |

The [developer workspace](agent-workspaces.md#project-work) can grow in place when the API server and execution nodes support [memory-backed emptyDir resizing](https://kubernetes.io/docs/tasks/configure-pod-container/resize-container-resources/). This is an opt-in alpha feature in Kubernetes 1.37. On a new managed cluster the installer passes `InPlacePodVerticalScalingMemoryBackedVolumes=true` to the API server, scheduler, controller manager and kubelets. For an existing cluster, enable the feature on the relevant components, use cgroup v2 and the standard kubelet mount root, and update the operator, scoped admission policies, operator Role and node service together. Only the operator receives `patch` on `pods/resize` in the workload namespace. The control and node-reader accounts receive no Pod mutation rights. Keep the original Pod until the node reports its actual capacity.

Use Linux x86-64 execution nodes. New managed servers, joining nodes and offline packages pin K3s `v1.37.3+k3s1`. The Kubernetes client targets 1.37. A beta.4 recovery keeps the verified running 1.36.7 cluster. Attaching to an existing cluster does not upgrade it. You need a certificate-verified administrator kubeconfig, Pod Security admission and a CNI that enforces **both** ingress and egress NetworkPolicy. Reserve a dedicated workload namespace with no other workload writers. Keep the API, worker and trusted node services outside it: the namespace will deny traffic by default.

The instructions below use Bash, `gh` with `attestation verify`, `jq`, `curl`, GNU `tar`/`sha256sum` and `kubectl`. You also need PostgreSQL for the placement journal. This example uses PostgreSQL for the public API's metadata and S3-compatible storage for retained files; those are separate from the placement journal.

<a name="verify-the-release-bundle"></a>
<a name="verify-the-installation-bundle"></a>

## Download the released installation bundle

Use the [Kubernetes archive from the release](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-beta.5). The example pins `v0.1.0-beta.5`, a prerelease; if deploying another version, select its tag deliberately. In the shell below, `install` is a fresh directory. Verify the signed manifest before extracting and check that the binaries and schemas belong to its tested source commit.

```bash
set -euo pipefail
tag=v0.1.0-beta.5
repo=mark0-cn/GoldenHoop
archive=goldenhoop-kubernetes-linux-amd64.tar.gz
work=$(mktemp -d)
install="$work/bundle"
mkdir "$install"
cd "$work"
gh release download "$tag" --repo "$repo" -p "$archive" -p "$archive.sha256" -p GOLDENHOOP-RELEASE.json
approval=$(jq -er .approval_commit GOLDENHOOP-RELEASE.json)
gh attestation verify GOLDENHOOP-RELEASE.json --repo "$repo" \
  --signer-workflow "$repo/.github/workflows/release-linux.yml" \
  --signer-digest "$approval" --source-ref refs/heads/main --source-digest "$approval"
digest=$(jq -er --arg name "$archive" --arg tag "$tag" 'select(.tag == $tag) | .files[$name].sha256' GOLDENHOOP-RELEASE.json)
printf '%s  %s\n' "$digest" "$archive" | sha256sum --strict --check -
sha256sum --strict --check "$archive.sha256"
tar --no-same-owner -xzf "$archive" -C "$install"
(cd "$install" && sha256sum --strict --check SHA256SUMS)
test "$(cat "$install/SOURCE_REVISION")" = "$(jq -er .source_commit GOLDENHOOP-RELEASE.json)"
```

Keep this directory for the installation, or copy the verified bundle to a stable path before configuring supervisors. It contains the API, worker, CLI, node programs, guest binaries and SQL under `sql/`. Runtime binaries, cluster credentials, database accounts and TLS keys come from your environment.

**Testing an unreleased change?** Maintainers can download the `goldenhoop-kubernetes-linux-amd64-candidate` artifact from the exact passing package check, verify its adjacent checksum and compare `SOURCE_REVISION` to the commit actually tested. For a source build, follow the [Linux packaging recipe](https://github.com/mark0-cn/GoldenHoop/blob/main/.github/actions/ci-installation/action.yml). Neither route is needed to install a release.

## Install and configure

<a name="prepare-the-runtime-and-apply-its-scope"></a>

### Identify the installation and its namespace

On a trusted control host, create the [PostgreSQL metadata database](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/control.md#postgresql-metadata). Set `metadata_url_file` to a private file containing its connection URL and `token_file` to the API bootstrap token file; give each file mode `0600` and the owner that runs the API. Use a certificate-verified connection for remote PostgreSQL. Start the API under your supervisor with this command:

```bash
"$install/bin/goldenhoopd" --postgres-url-file "$metadata_url_file" api \
  --bind 127.0.0.1:8080 --token-file "$token_file"
```

In an administrator shell on that host, set `GOLDENHOOP_ENDPOINT=http://127.0.0.1:8080` and export it and `GOLDENHOOP_API_TOKEN` (the token from the private file). Use HTTPS or a tunnel from another machine. Read the installation UUID from the API. A new installation has no worker yet, so `worker_ready: false` is expected at this step.

```bash
health() {
  printf 'Authorization: Bearer %s\n' "$GOLDENHOOP_API_TOKEN" |
    curl --fail --silent --show-error --noproxy '*' --header @- \
      "${GOLDENHOOP_ENDPOINT%/}/healthz"
}
instance=$(health | jq -er .installation_id)
printf 'installation: %s\n' "$instance"
```

Set `config` to the administrator kubeconfig path, `context` to the target context and `ns` to the new workload namespace. Set the namespace label `pod-security.kubernetes.io/enforce` to `baseline` for the supervised gVisor and Kata profiles, or `restricted` for Firecracker. Plain Pod reservations without a supervisor also use `restricted`.

```bash
k() { kubectl --kubeconfig "$config" --context "$context" "$@"; }
k get nodes
```

For a new installation, set `enforcement` to the value above. Choose an unused namespace name and create it with the label in place. `create` refuses to change a namespace that already exists. Skip this block when checking an existing installation.

```bash
k create namespace "$ns" --dry-run=client -o json |
  jq --arg level "${enforcement:?set the Pod Security level for this runtime}" \
    '.metadata.labels["pod-security.kubernetes.io/enforce"] = $level' |
  k create -f -
```

Check the namespace and its current policies:

```bash
k get namespace "$ns" -o json | jq '{uid: .metadata.uid, enforcement: .metadata.labels["pod-security.kubernetes.io/enforce"]}'
k -n "$ns" get networkpolicies
```

Record the namespace UID for the scope. A namespace recreated under the same name has a new UID. On a fresh install the policy list must be empty; on reapply the installer's exact default-deny policy is allowed. Do not remove an existing application's policies to make this check pass.

### RuntimeClass for gVisor and Kata

Set `class` to the approved RuntimeClass name. Configure its handler on **each eligible node**. For gVisor, configure the loopback handler with `network = "none"` and `gvisor-marker-file = "true"`. For Kata, give each node its own non-overlapping subnet, configure the handler's detached CNI and set `internetworking_model = "none"` in Kata. See [node setup and guard configuration](kubernetes-reservation.md) for both handlers. Register the PodAllocation CRD before granting scoped writers access:

```bash
"$install/bin/goldenhoop-kube-operator" crd | k apply --server-side -f -
k wait --for=condition=Established crd/podallocations.goldenhoop.io --timeout=60s
k get runtimeclass "$class" -o json | jq '{uid: .metadata.uid, handler}'
```

Set `installer_profile=pod`. Create a JSON scope file and set `scope` to its absolute path. Both profiles use `namespace`, `namespaceUid`, `installationId` (the API UUID above) and `runtimeClasses`, a map from class name to the observed UID. For [gVisor](kubernetes-reservation.md#public-gvisor-profile), set `gvisorLoopback.runtimeClass`, `gvisorLoopback.guardImage` and `agentImage`. For [Kata](kubernetes-reservation.md#public-kata-profile), set `kataDetached.runtimeClass`, `kataDetached.guardImage` and `kataDetached.agent` with `image` and `guestTaskLimit`. Use trusted image digests; the installer can check the class identity but cannot install a runtime on a node. For [managed volumes](kubernetes-managed-volumes.md), also pin the StorageClass and CSI driver UIDs and use a StorageClass with reclaim policy `Delete`.

For example, to build a gVisor scope without managed volumes, set `guard_image` and `agent_image` to the two approved digest references, then read the names and UIDs directly from the target cluster:

```bash
scope="$work/gvisor-scope.json"
jq -n --arg ns "$ns" --arg ns_uid "$(k get namespace "$ns" -o jsonpath='{.metadata.uid}')" \
  --arg instance "$instance" --arg class "$class" --arg uid "$(k get runtimeclass "$class" -o jsonpath='{.metadata.uid}')" \
  --arg guard "$guard_image" --arg agent "$agent_image" \
  '{namespace:$ns, namespaceUid:$ns_uid, installationId:$instance, runtimeClasses:{($class):$uid},
    gvisorLoopback:{runtimeClass:$class, guardImage:$guard}, agentImage:$agent}' > "$scope"
```

### Firecracker KVM node pool

Skip the CRD and RuntimeClass steps. Kubernetes schedules an inert reservation Pod; the node manager, not that Pod, starts the microVM. Enable the Node authorizer and NodeRestriction. As a cluster administrator, label only the nodes that have the trusted manager, KVM and pinned guest assets. Set `pool` to the pool label value and check membership:

```bash
pool_label=goldenhoop.io.node-restriction.kubernetes.io/firecracker-pool
k get nodes -l "$pool_label=$pool" -o custom-columns='NODE:.metadata.name,UID:.metadata.uid'
```

Set `installer_profile=firecracker` and point `scope` to your JSON file. Set `installation` to the API UUID, `namespace` and `namespaceUid` to the dedicated namespace, `pool` to its node pool, `reservationImage` to the inert image digest and `eligibleNodes` to a map of node names to the UIDs above. The worker uses the **guest root disk digest** for sandbox creation, not the reservation image. Register each node's mutually authenticated route and private journal as described in [Firecracker placement](kubernetes-firecracker.md#public-worker).

<a name="prepare-trusted-assets"></a>

### Apply only the selected scope

If building your trusted image from the bundle, set `target` to `packaged-agent` for gVisor or `packaged-microvm-rootfs` for the Firecracker guest filesystem, and `trusted_image` to the build tag. For Kata, package the supplied static agent and guard in their approved images. Pin the resulting image or disk digest in the corresponding configuration.

```bash
docker build --target "$target" --build-context "goldenhoop_bundle=$install" \
  --file "$install/config/agent.dockerfile" --tag "$trusted_image" "$install"
```

Render the declarations against the live cluster. This reads the namespace, class or node UIDs; it leaves the cluster unchanged. Review the kinds, names and namespaces before applying them:

```bash
manifest="$work/scope-manifests.json"
"$install/bin/goldenhoop-kube-operator" installation-manifests \
  --profile "$installer_profile" --scope "$scope" --kubeconfig "$config" --context "$context" > "$manifest"
jq -r '.items[] | [.kind, (.metadata.namespace // "-"), .metadata.name] | @tsv' "$manifest"
```

```bash
k apply --server-side -f "$manifest"
```

If the cluster changes between these commands, render again before applying. Keep the applied manifest with the scope: it identifies the service accounts, grants and policies that belong to this installation.

<a name="configure-and-start-the-services"></a>

### Run the API and worker together using the signed installer

On a trusted Linux amd64 service host, the bundle's `bin/goldenhoop-cluster.py` can supervise both processes for **one** supervised backend. Use its `--role scope` plan and confirmation in place of manual `kubectl apply` above: it records ownership and the instance binding, and refuses to adopt unmarked resources. Start the selected node services and, for gVisor/Kata, the scoped Pod operator. The installer does not provision PostgreSQL, S3, the CNI or a node runtime.

Use the installation UUID obtained above and stop your bootstrap API before choosing the same loopback endpoint. Keep the original metadata database. Prepare the worker JSON described below with an explicit `isolation` of `gvisor`, `kata` or `firecracker`. In the private service file, use absolute paths to credentials owned by the service account with mode `0600`. A service file looks like this:

```json
{
  "bind": "127.0.0.1:8080",
  "metadataUrlFile": "/etc/goldenhoop/metadata-url",
  "tokenFile": "/etc/goldenhoop/api-token",
  "workerConfig": "/etc/goldenhoop/worker.json",
  "s3Endpoint": "https://artifacts.example.internal",
  "s3Bucket": "goldenhoop-a",
  "s3Region": "us-east-1",
  "s3AccessKeyFile": "/etc/goldenhoop/s3-access-key",
  "s3SecretKeyFile": "/etc/goldenhoop/s3-secret-key"
}
```

Install Python 3, `kubectl` and `psql` on the service host. Use a dedicated API bearer of at least 32 characters. The S3 credentials must allow signed `HeadBucket` on the selected bucket as well as the worker's artifact operations. Supply distinct, restricted worker and reader ServiceAccount kubeconfigs, verified private node routes and client certificates. PostgreSQL URLs off loopback must use `sslmode=verify-full`. Control and placement may share one database if the expected schemas and privileges are available; **separate GoldenHoop installations** each need independent metadata, API endpoint and credentials.

```bash
wizard="$install/bin/goldenhoop-cluster.py"
service=/etc/goldenhoop/cluster-service.json
review="$work/service-plan"
args=(--backend "$backend" --role service --scope "$scope" --kubeconfig "$config"
      --context "$context" --namespace "$ns" --output "$review" --service-files "$service")
python3 -I "$wizard" "${args[@]}" --plan-only
# Inspect the complete plan and enter its displayed SHA-256 yourself.
read -r -p 'Approved service plan SHA-256: ' approved
python3 -I "$wizard" "${args[@]}" --confirm-plan "$approved"
python3 -I "$wizard" --serve-from "$review" --service-files "$service" --check-service
# Run the following foreground command under your Linux service supervisor.
python3 -I "$wizard" --serve-from "$review" --service-files "$service"
```

In the [interactive installer](interactive-installation.md), cluster role `4` also installs and starts the systemd unit `goldenhoop-cluster-<installation UUID>.service`. The lower-level commands above show the plan, confirmation and service start separately.

The service role checks the complete existing scope. Confirming stages the signed binary and claims one immutable backend, namespace UID and loopback endpoint in this installation's metadata. No service starts at confirmation. On startup the supervisor rechecks these dependencies, starts its API and worker, and writes a dated `service-observation-*.json` only upon observing the original API UUID, worker heartbeat and single available Kubernetes profile. Use the public create/file/exec/delete check below to verify the caller's workload and cleanup. The observation records the time it was true; use authenticated health and profiles for current service status. Storage expansion, GPU and multi-backend configurations require their dedicated guides. The desktop viewer is local-only.

### Connect the worker to the nodes

Stop journal writers before installing the schema. As the database administrator, run the packaged scripts in the placement database in this order.

1. For gVisor or Kata, run `sql/allocation-journal-v1.sql`. For Firecracker, run `sql/node-vm-journal-v1.sql`.
2. For gVisor with [managed volumes](kubernetes-managed-volumes.md), run `sql/volume-journal-v1.sql`, then `sql/volume-leases-v1.sql` in **the same placement database**. The lease triggers refer to both the allocation and volume tables.
3. Grant the service roles the [journal permissions](kubernetes-reservation.md#postgresql-dispatch-journal) for their path. Before resuming writes, check that the worker's `journalUrlFile` selects the placement database and `metadata_url_file` selects the API database.

For gVisor/Kata, start the operator with its scoped identity and the [node routing service](kubernetes-reservation.md#private-node-routing) on eligible nodes. For Firecracker, start the [registered node listener](kubernetes-firecracker.md). Give the worker separate writer and reader kubeconfigs for the same cluster, as specified by its profile. Issue short-lived TokenRequest credentials for the generated Kubernetes service accounts used outside the cluster, with the cluster CA and renewal before expiry. Do not put kubeconfigs, database credentials or node TLS keys in a workload.

Set `worker_config` to the absolute path of the [gVisor](kubernetes-reservation.md#public-gvisor-profile), [Kata](kubernetes-reservation.md#public-kata-profile) or [Firecracker](kubernetes-firecracker.md#public-worker) worker configuration. Give the worker its [S3 endpoint, bucket and credentials](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/artifacts.md), including `GOLDENHOOP_ARTIFACT_BACKEND=s3`. Start it under supervision where it can reach the API's private loopback handoff:

Set `worker_metadata_url_file` to the connection file for the **same metadata database**. If the API and worker run as the same Unix user, reuse `metadata_url_file`. If they run under different accounts, give the worker its own file, owned by its account with mode `0600`; making the API file group-readable will be refused.

```bash
"$install/bin/goldenhoopd" --postgres-url-file "$worker_metadata_url_file" worker \
  --runtime kubernetes --kubernetes-config "$worker_config"
```

### Verify which nodes count toward command capacity

A managed installation selects the local execution route. Adding a Ready K3s agent alone does not register a GoldenHoop executor. In a prepared multi-node gVisor installation, run the private node service on each intended node, configure its pinned route for both the operator and worker, then select the service role with node observation enabled. The plan records the Node UIDs and RuntimeClass selector after checking the routes. Review the plan again after replacing a node or changing the selector.

In **Cluster and nodes**, check each command route. Only matching nodes with a recent capacity sample contribute to the estimate. Kubernetes still decides placement. For an acceptance check, schedule new tasks on both nodes and confirm the actual Pod bindings. A hibernated native desktop still needs its original verified host and disk.

### Share one control plane across sandboxes and desktops

On an Ubuntu 24.04 x86-64 KVM node, open **Kubernetes** in the installer and choose **5 Use Kubernetes to schedule sandboxes and resumable desktops**. The host needs cgroup v2, systemd 254 or later and a working `/dev/kvm`. Load a trusted development image archive if you need environments such as Python or Rust. Use the cluster API token for the whole installation. The HTTPS entry point uses your selected server IP.

| Action | Owner |
| --- | --- |
| Sign in, manage projects, issue keys and edit quota | One API records revisions, operations, grants, workspace state and quota in PostgreSQL |
| Start a command or development sandbox | The Kubernetes worker submits a gVisor workload |
| Start or restore a desktop | The desktop worker waits for a reservation Pod to bind to the designated Kubernetes node and verifies its identity before the node's Firecracker manager can use KVM |
| View a desktop or preview an app | The HTTPS gateway forwards to one API and manages browser connections and temporary preview links |

Edit quota once in the overview. Commands, development workloads, desktops and idle warm slots all reserve capacity until cleanup completes. Each desktop must also fit the KVM node. PostgreSQL holds the hibernation record. Memory and disk snapshots still require the original node storage. Back up the snapshot files as well.

The installer starts one API and two execution processes on the same host. To move the API, Kubernetes worker and operator into the cluster while retaining desktop scheduling, follow the [single-node Helm guide](helm.md#shared-workbench-on-one-kvm-node). Each role has one active worker. If a worker disappears, the other role can continue. Check `shared_control` and `profiles_ready` in `/healthz` and the installation ID in `/v1/quota`. Expect both `kubernetes-gvisor` and `local-firecracker`. The latter names the node executor. The scheduler binding is still mandatory.

**Existing installations** should verify backups and drain workloads first. The installer does not import the old gateway and desktop SQLite records or extend old grants. Keep original installation IDs intact. Once scoped workers claim the database, it refuses an exclusive worker. Rollback requires matching pre-cutover services, metadata and node storage.

## Verify the installation

In the client shell, set `profile` to the public profile from the table (for example, `kubernetes-gvisor`). First check the API identity, worker heartbeat and selected profile:

```bash
cli="$install/bin/goldenhoop"
health | jq -e --arg id "$instance" 'select(.installation_id == $id and .worker_ready == true)'
"$cli" profiles | jq -e --arg p "$profile" '.[] | select(.id == $p and .availability == "available")'
```

`available` means the worker has contacted a real guest and confirmed collection of its probe. Now check that a caller can use the profile. Set `image` to the approved supervised image digest or Firecracker root disk digest. Set `cpu` (millicores), `memory` (bytes in whole MiB), `pids` and `ttl` (seconds) to values admitted by your configuration. For gVisor, `pids` must match the fixed kubelet limit; for Kata it must match `guestTaskLimit`. The example uses a guest containing `/bin/cat`, and a bearer token allowed to create, run commands and delete test sandboxes.

```bash
key=$(cat /proc/sys/kernel/random/uuid)
created=$("$cli" create --profile "$profile" --image "$image" --ttl "$ttl" \
  --cpu-millis "$cpu" --memory-bytes "$memory" --pids "$pids" --idempotency-key "$key")
id=$(jq -er '.sandbox.id' <<<"$created")
printf '%s\n' "$id" > "$work/sent"
passed=false
if "$cli" file-put "$id" "$work/sent" verify.txt &&
   "$cli" exec "$id" -- /bin/cat /workspace/verify.txt > "$work/observed" &&
   cmp "$work/sent" "$work/observed"; then
  passed=true
fi
"$cli" delete "$id"
"$cli" get "$id" | jq -e 'select(.state == "terminated" and .cleanup == "complete")'
test "$passed" = true
```

The file contains this sandbox's UUID. Comparing its bytes checks the file API, guest command and returned stdout together. A passing run also leaves `state: terminated` and `cleanup: complete` on **that same ID**. If create times out, keep the key and the sandbox/operation IDs printed on stderr. Inspect them before retrying; use the original key and identical request if acceptance is uncertain.

## Troubleshoot

| What you see | What to check next |
| --- | --- |
| Scope rendering names a namespace, class or pool mismatch | Compare the live UID, Pod Security label and handler or pool label to the saved scope. A recreated object needs reconciliation; changing the recorded UID cannot recover the original workload. |
| The API answers but the profile is unavailable | Read `reason` from `"$cli" profiles`. Check the worker's database and private node routes; then check the gVisor guard/handler, Kata CNI/guard, or the registered Firecracker node's KVM and pinned assets. GoldenHoop does not select a weaker profile. |
| A sandbox still has pending or unknown cleanup | Use `"$cli" get "$id"` for the sandbox and `"$cli" operation "$operation_id"` for the delete operation, if you have its ID. Keep the worker, journal and node available. Inspect the original allocation or VM receipt before changing anything. Removing a finalizer, deleting the namespace or dropping the journal would destroy information the worker needs to confirm collection. |

<a name="recovery"></a>

## Back up and recover an installation

For one backup of databases, object storage and disks, first review [full backup and drills](operations.md#full-backup). Also check these cluster-specific resources.

Stop admitting writes, wait for in-flight operations to settle and record unresolved IDs before stopping the API and worker. A database dump does not freeze a live guest. If you need one recovery point across the journals, S3 objects and guest disks, quiesce their writers too before copying the data. Save the public database (`pg_dump --format=custom`), the S3 objects it references with keys and checksums, and the placement journals. Keep the original scope, node identities, PVCs or guest disks and service configuration, including the vault key if used.

Restore PostgreSQL into an empty database with `pg_restore --exit-on-error`. Restore objects behind the original S3 endpoint and bucket; the worker rejects a different artifact namespace. Start one worker against the restored metadata and original runtime state. Check the installation UUID, profile and any outstanding IDs before reopening traffic. The [storage recovery test](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/development/verification.md#what-acceptance-covers) replaces PostgreSQL and S3 with a real Docker sandbox; rehearse the Kubernetes journals, PVCs and node disks separately.

<a name="remove"></a>

## Retire the installation

Stop accepting new work. Keep the worker and node services running until all sandboxes owned by this installation report complete cleanup. Decide which retained artifacts and volumes to keep or export; deleting a sandbox does not mean its retained data can be discarded. Then stop the services and remove their scoped grants and policies using the saved manifest after checking current ownership. Leave shared CRDs, RuntimeClasses, StorageClasses and other installations' resources alone. Delete the namespace only if it is still the dedicated namespace you created (same UID) and contains nothing you need.

## Tested configurations

[Release acceptance](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/development/release.md#what-release-acceptance-verifies) checks the administrative installation in a fresh kind cluster and tests the packaged gVisor, Kata and Firecracker runtimes separately. Applying the manifest alone has not exercised a guest, an attached volume or a recovery on your cluster.
