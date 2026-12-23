# Install the Kubernetes control plane with Helm

[简体中文](helm.zh-CN.md)

If your projects need desktops or the QEMU provider, use the [shared workbench](#shared-workbench-on-one-kvm-node). The default chart below serves command workloads and disables the desktop endpoint.

## Command workloads with standby workers

Use the [Kubernetes installation guide](kubernetes-installation.md) to prepare
the dedicated workload namespace, approved runtime, node routes, operator,
PostgreSQL metadata and allocation journal, and S3 store. Use a separate
control namespace. Stop the existing API and worker for this installation
before moving them to Kubernetes. The chart runs these two roles together
because their private RPC uses loopback.

Build the control image from the verified Kubernetes archive using
[the control Dockerfile](../packaging/helm/Dockerfile) and the directory
containing `bin/` as the Docker build context. Push to your registry and
record the image digest. The chart also needs HAProxy 3.x by digest.

Create the following Secrets in the control namespace through your existing
secret management process. The chart references their names only.

| Default Secret | Keys |
| --- | --- |
| `goldenhoop-api` | `api-token`, `metadata-url` and any required database CA files |
| `goldenhoop-worker` | Same `metadata-url`, `worker.json`, scope, reader and writer kubeconfigs, journal URL, node routes, certificates and keys |
| `goldenhoop-s3` | `endpoint`, `bucket`, `region`, `access-key` and `secret-key` |
| `goldenhoop-gateway` | `server.pem` with certificate chain and private key, plus `ca.crt` for verifying peers |

Reference configuration files under `/private/` using the secret key as
the basename. Use TLS certificates covering the service and the peer DNS
name, for example `lab-gh.control.svc.cluster.local` and
`lab-gh-peer.control.svc.cluster.local`. For a different DNS suffix set
`clusterDomain`. Change the configuration Secret name to roll out a rotation.

```bash
helm upgrade --install lab packaging/helm/goldenhoop --namespace control \
  --set-string image="$CONTROL_IMAGE" --set-string proxyImage="$PROXY_IMAGE" \
  --atomic --wait --timeout 15m
kubectl -n control get pods,services,pdb
```

The default two replicas share the original PostgreSQL worker lock. Before waiting
for ownership, each standby checks its own private worker configuration, installation ID,
journal connection, artifact namespace and S3 listing. Only the owner starts
workload probes. Each API checks its pod-local registration against the
fresh database heartbeat. HAProxy probes `/console/` on the private peer
service and routes to the current owner with TLS verification and zero
automatic retries. During failover, retrieve the operation using its original
idempotency key. For single-pod operation use `replicas=1`. With
`observeNodes=false` the chart omits cluster-wide Node listing permission.

The deployment checks each API on the local peer port, the worker's verified
standby or active marker, and the gateway's service route independently.
During voluntary disruption the default PodDisruptionBudget allows one
unavailable Pod for two or more replicas. A single replica has no disruption
budget. The deployment's rolling update allows one surge Pod and zero
unavailable Pods. Reserve space for that additional Pod.

Use the same `--atomic --wait` flags when changing the version or Secret
names. Helm 3 rolls back failed upgrades and removes failed first installs.
Verify the deployed revision with `helm history lab -n control`, the worker's
profile and the existing installation ID before admitting new workloads.
Keep a recovery point for external PostgreSQL, journal, S3 and persistent
volumes. Helm rollback only covers Kubernetes release resources.

To export traces set `traceEndpoint` to the collector's HTTPS endpoint,
including `/v1/traces`. See [metrics and tracing](diagnostics.md#monitor-operations).

Connect to the HTTPS service and follow the [workload check](kubernetes-installation.md#verify-the-installation).
For a failover drill in a disposable cluster, retire the active pod, wait
for the replacement worker's profile and check the original installation ID,
stored artifact, a fresh workload and observed cleanup.

Run `python3 tests/helm_contract.py` with Helm 3 and PyYAML for offline lint
and rendering checks. The online installer cluster job also installs the
packaged chart on its disposable K3s host. It injects an invalid worker
configuration, checks automatic rollback, retires the primary Pod, and
interrupts the node's authenticated route during a running command. The
receipt binds the chart digest, the old and new control Pods, the original
workload Pod, the original execution and confirmed CRI collection. This
drill covers a temporary loss of the node route with the underlying Pod intact.

## Shared workbench on one KVM node

Choose this mode for a single project list, sign-in and quota across development environments and resumable desktops. The API and Kubernetes worker share **one** Pod. A second Deployment runs the operator. The node router, desktop worker, Firecracker manager and public HTTPS entry stay on the node. Replacing the Pod briefly interrupts requests. It cannot fail over to a second machine.

### Prepare the existing installation

1. Start with the [scheduled sandbox and desktop installation](kubernetes-installation.md#share-one-control-plane-across-sandboxes-and-desktops). Verify the installation ID, node name and UID, desktop digest, workload namespace, private IPv4 address and Kubernetes API address. Check KVM, systemd 254+, cgroup v2 and a working reservation. The offline helper below expects the installer’s default loopback ports, one approved gVisor node and dedicated PostgreSQL and S3. An external database or a multi-node pool requires its own reviewed routing.
2. Preserve the same project IDs, service credential key and access grants. Back up PostgreSQL, the allocation journal, object data, registry, node disks, memory checkpoints, K3s data and matching keys. Restore an isolated copy before the switch. A node-bound registry requires a private writable claim on the selected node. Check its capacity separately from the VM disks. Only enable whole-machine retention after a successful CSI clone test.
3. Use the same reviewed revision for both executables and the chart. On a trusted Linux amd64 builder with a merged `/usr` tree, binutils, CA certificates and the supported Rust toolchain, run the commands below. Use an empty, private working directory outside the checkout for the output.

```bash
export GOLDENHOOP_BUILD_REVISION="$(git rev-parse HEAD)"
cargo build --release --locked -p goldenhoop-control --bin goldenhoopd --features kubernetes
cargo build --release --locked -p goldenhoop-kubernetes --bin goldenhoop-kube-operator --features runtime
```

Place those two binaries, `haproxy`, `viewer.json` and the published `goldenhoop-<platform>-<sha256>[.exe]` clients listed in `control.json` in `$INPUT`. Supply the approved `SHA256SUMS` with two spaces between the digest and each basename. Never use a directory containing installation keys as the build context. Keep the builder’s system packages pinned. The relay needs HAProxy with TLS, DNS and health-check support.

```bash
python3 packaging/helm/build_shared_images.py --input "$INPUT" --output "$WORK/images" \
  --revision "$GOLDENHOOP_BUILD_REVISION" --repository "$REGISTRY/goldenhoop"
```

Import `control.tar` and `transport.tar` into the node’s Kubernetes containerd namespace or publish them to the reviewed registry. Verify the manifest digests against `images.json`. Check pull access in **both** namespaces. Set `PROXY_IMAGE` to `proxyImage` from this file.

### Prepare the links and role credentials

Run as the installer owner on the original node, with Python 3.10+, PyYAML and `umask 077`. Set `WORK` to an absolute directory with mode 0700. Use absolute input paths under `PRIVATE_ROOT`. `OPERATOR_CONFIG` is the scoped reservation kubeconfig. Never give workloads or the operator an administrator kubeconfig. The examples use release `lab` and namespaces `control` and `data`. Match `DATA_INSTANCE` to the existing storage Pods’ `app.kubernetes.io/instance` label. Confirm the names `postgres` and `s3` select the intended Pods.

```bash
python3 packaging/helm/project_shared.py --private-root "$PRIVATE_ROOT" \
  --service "$SERVICE" --exit-routes "$EXIT_ROUTES" --operator-kubeconfig "$OPERATOR_CONFIG" \
  --installation "$INSTALLATION_ID" --api-server "$APISERVER" --node-name "$NODE" \
  --node-uid "$NODE_UID" --node-address "$NODE_IP" --output "$WORK/roles"
python3 packaging/helm/render_transport.py --release lab --control-namespace control \
  --data-namespace data --data-instance "$DATA_INSTANCE" --node-address "$NODE_IP" \
  --dns "$CLUSTER_DNS_IP" --proxy-image "$PROXY_IMAGE" --output "$WORK/links"
```

Both tools prepare files offline. Review the output privately. Use a new versioned Secret name whenever an input changes. The Pod copies configuration into private memory on startup.

| Destination | Required inputs |
| --- | --- |
| Control namespace | One Secret per directory in `roles`. Set `apiSecret`, `workerSecret`, `storageSecret` and `shared.operatorSecret` to the respective names. Use `observeNodes=false` without a verified observer identity. |
| `tlsSecret` in control | `server.pem`, `ingress-ca.crt`, `desktop-ca.crt`, `desktop-client.pem`, `storage-ca.crt` and `storage-client.pem`. |
| `postgres-private-tls` and `s3-private-tls` in data | Each needs its own `server.pem`, `storage-ca.crt` and `link.cfg` from the corresponding generated `.cfg` file. |
| Node service | `host.cfg` and six systemd credentials. Use `WorkingDirectory=%d` with `ingress-ca.crt`, `ingress-client.pem`, `desktop-ca.crt`, `desktop.pem`, `storage-ca.crt` and `host-storage-client.pem`. |

Use separate trust roots for ingress, desktop and storage. Each PEM contains its certificate chain and private key. Match server DNS SANs to `names.json`, including the custom cluster suffix if set. Keep CA keys outside the Pods. Validate each config with `haproxy -c` in its actual mount layout. Require client certificates and verify that an unauthenticated connection fails. The PostgreSQL and S3 clients retain their loopback URLs. HAProxy verifies the remote certificate and DNS name on each cross-Pod link.

### Cut over and verify

1. Review `transport.json` and the two strategic merge patches. Validate with server dry-run. Apply the private Services and NetworkPolicies, then patch each existing StatefulSet with `kubectl -n data patch statefulset NAME --type=strategic --patch-file FILE`. Wait for each rollout. Verify its PVC identity and the database or S3 health. Check existing policies for broader ingress. Never expose the raw storage ports to workloads.
2. Drain requests, confirm zero pending allocations and stop the original API, both workers, operator and storage port forwards. Retain their configuration. Bind the authenticated node route to `$NODE_IP:18443`. Limit it and the desktop link on 18444 to the trusted paths. Run the unprivileged host HAProxy with the reviewed `host.cfg`. It serves local clients on 17893, 17432 and 17900. Start the node worker with the same placement, Firecracker manager and storage configuration, adding `worker --shared-worker --runtime firecracker --desktop-rpc-port 17894` to the corresponding daemon options. Never start a second desktop owner.
3. Prepare `$WORK/values.yaml` with the following fields. Use actual digest and ID values. Set `shared.registryClaim` only for a configured QEMU provider. Preserve its registry under `/registry/data`. Use a separate claim from PostgreSQL and S3.

```yaml
image: "<control repository>@sha256:<digest>"
proxyImage: "<transport repository>@sha256:<digest>"
replicas: 1
apiSecret: lab-api-v1
workerSecret: lab-worker-v1
storageSecret: lab-s3-v1
tlsSecret: lab-transport-v1
shared:
  enabled: true
  build: "<40 lowercase hex characters from GOLDENHOOP_BUILD_REVISION>"
  operatorSecret: lab-operator-v1
  nodeName: "<registered hostname label>"
  nodeUID: "<registered Kubernetes node UID>"
  nodeAddress: "<private IPv4>"
  desktopImage: "sha256:<approved rootfs digest>"
  nodeTLSName: desktop.gh.internal
  postgresService: postgres-private.data.svc.cluster.local
  s3Service: s3-private.data.svc.cluster.local
  registryClaim: ""
```

```bash
helm upgrade --install lab packaging/helm/goldenhoop -n control -f "$WORK/values.yaml" --wait --timeout 15m
kubectl -n control rollout status deployment/lab-gh
kubectl -n control rollout status deployment/lab-gh-operator
```

Verify the original installation ID, `shared_control`, `build_revision` and ready profiles via the authenticated API. Reconnect from the original HTTPS address. Test a disposable project, version restore, desktop sleep and wake, browser preview and resource collection. Recycle the control Pod while idle and repeat a request. A brief 503 is expected until the local worker registration matches the database. Resume requests only after all checks pass. Keep versioned node settings and an encrypted recovery copy of credentials. Remove temporary plaintext projections.

**Rollback** first stops ingress and both new Deployments. Confirm the old owner can safely claim the same state. Restore the original node route, data connections, operator and API with matching service enablement. When writes have occurred, reconcile them or recover a consistent backup in isolation before switching. Helm rollback alone cannot restore externally managed certificates, database rows, PVCs or node disks.

## Storage and recovery checks

On a shared installation, record the sizes of the two bound claims in `shared.storagePlan`. Use integer MiB for `postgres_mib` and `object_mib`. Set `shared_local_path` to true only after confirming the database, object store and registry use the same node filesystem. The console then distinguishes requested sizes from measured headroom. With independently enforced claims, leave half of each request for maintenance and metadata. Do not recreate a live stateful service to change its PVC declaration.

For a stopped deployment, include the registry and mount all required immutable base disks, working disks and restore points read-only for the backup operator. Do not mount guest filesystems. Add one `system_disks` entry per logical disk UUID to the private recovery configuration. Pin `claim_uid`, absolute `source` and the SHA-256 of the **raw** bytes as `sha256`. Keep the project database, object store and the Firecracker records with the same recovery set.

```yaml
system_disks:
  "<logical-disk-uuid>":
    claim_uid: "<bound-pvc-uid>"
    source: /private/readonly/disk.img
    sha256: "<reviewed-raw-sha256>"
```

Run `goldenhoop backup create --quiesced --config "$PLAN"` after stopping all writers. Keep the returned ID. Run `goldenhoop backup drill "$ID" --config "$PLAN"` before switching versions. A restore into a **new** destination verifies each reconstructed file under `system-disks/<uuid>/disk.img`. Rebinding a new PVC, installing its credentials, verifying node placement and boot-testing each environment remain separate administrative operations. Keep an independent copy off the host.

The batch schema upgrade is forward-only for the old binaries. Take a database backup before first start. If rollback is necessary, quiesce all writers and restore the matching database, deployment and disk receipts together. Never replay old Kubernetes object UIDs onto new disks.

<a name="vm-web"></a>

## Optional web access for display-only desktops

Use a dedicated KubeVirt namespace with an IPv4 CNI that enforces both directions of NetworkPolicy, including traffic to node addresses. Verify denial of direct traffic with a disposable Pod before enabling this feature. Do not enable it on a cluster with permissive overlapping policies, a source NAT between guest Pods and the gateway, or an untrusted namespace administrator.

```yaml
shared:
  enabled: true
  registryClaim: qemu-registry
  vmWeb:
    enabled: true
    namespace: goldenhoop-qemu
    providerAccount: goldenhoop-qemu
```

Use the actual namespace and provider account from your QEMU configuration. These settings can inherit the matching values from `shared.diskCopy`. The chart adds an internal IPv4 Service, denies launcher ingress, and limits opted-in launchers to the control Pod's dedicated DNS and web ports. The provider can read this Service and list policies in the guest namespace. The shared API checks the Service and egress rules on startup. The worker checks again before attaching an e1000 NIC with [KubeVirt masquerade](https://kubevirt.io/user-guide/network/interfaces_and_networks/#masquerade). A missing check blocks the online launch.

Verify offline, denied, allowed and revoked access from a disposable desktop before opening access to users. Keep isolation in place for the entire VM lifetime. Drain online guests before disabling the feature or rolling back the chart. See the [desktop guide](agent-workspaces.md#qemu-disks).

<a id="desktop-tools"></a>

## Enable uploads and native snapshots for Windows

Use a single-writer shared workbench with a local registry volume and the control and KubeVirt launcher Pods on the same Linux amd64 node. This requires standard kubelet paths, a non-root KubeVirt launcher using UID 107, the libvirt QEMU client library and QEMU support for native snapshot jobs over QMP. The node helper checks the exact launcher and drops privileges before opening libvirt. Keep the registry private to the controller. The control Pod needs no access to the kubelet directory.

For the first installation set `REGISTRY` to the real directory on the claim containing `installation`. Verify owner 65532 and no group or other access. Set `QEMU_NAMESPACE` and `INSTALLATION_ID` to the dedicated namespace and installation UUID. Build from the matching source revision. On Ubuntu install `libvirt0`. The volume must be mounted before the socket starts. On a separate data disk add a socket drop-in with `RequiresMountsFor=` and `ConditionPathIsMountPoint=` for the actual mount point.

```bash
cargo build --release --locked -p goldenhoop-control --features kubernetes --bin goldenhoop-desktop-node
test -n "$QEMU_NAMESPACE" && test -n "$INSTALLATION_ID" && test -n "$REGISTRY" && sudo test -f "$REGISTRY/installation" || exit 1
sudo install -Dm0755 target/release/goldenhoop-desktop-node /usr/local/libexec/goldenhoop-desktop-node
sudo install -m0644 packaging/systemd/goldenhoop-desktop-tools{.socket,@.service} /etc/systemd/system/
sudo ln -sT "$(sudo realpath -e "$REGISTRY")" /var/lib/goldenhoop-desktop-tools
printf '%s\n' "GH_DESKTOP_NAMESPACE=$QEMU_NAMESPACE" "GH_DESKTOP_INSTALLATION=$INSTALLATION_ID" \
  GH_DESKTOP_UPLOAD_MIB=256 GH_DESKTOP_RESERVE_MIB=16384 |
  sudo tee /etc/goldenhoop-desktop-tools.conf >/dev/null
sudo systemctl daemon-reload
sudo systemctl enable --now goldenhoop-desktop-tools.socket
sudo stat -c '%u:%g:%a %F' "$REGISTRY/desktop-node.sock"
```

Check for `65532:65532:600 socket` and merge the following example into the existing Helm values. The lower of the two upload limits applies per file. This example leaves at least 16 GiB free after allowing for VM memory on the launcher disk. It sets a 32 GiB aggregate budget for native memory states. Each point reserves the configured guest memory against global, user and template quotas. Subsequent disk writes use additional space. For thin provisioning monitor the backing datastore separately. Zero disables the corresponding feature.

```yaml
shared:
  desktopTools:
    enabled: true
    snapshotMemoryMiB: 32768
    uploadMiB: 256
```

[Verify uploads and native snapshots](agent-workspaces.md#qemu-disks) in a disposable desktop. The guest needs a single ephemeral QCOW2 system disk over a read-only base for native snapshots. Uploads need the Windows QEMU Guest Agent file commands, `guest-exec` and `guest-exec-status`. The node uses fixed operations for staging and directory listing. With a dedicated disk copy or VM web provider, set `shared.desktopTools.screenshots=true` for optional test captures. Set `shared.desktopTools.pauseControl=true` only when the provider needs to pause and resume a VM. The Role grants these subresources in that namespace only. Finish active work before disabling the Helm option and stopping the socket. Keep separate off-host backups.

### Windows project disks and hibernation

Upgrade the API, worker and desktop node together. The dedicated KVM node needs `/usr/bin/qemu-img`, `/usr/sbin/mkntfs` and libvirt file descriptor passing on Unix sockets. Check the QEMU service account, disk headroom and native snapshot budget. Mount the same registry PVC and node socket for both the API and worker. Test with a disposable guest first.

```yaml
shared:
  desktopTools:
    enabled: true
    privateDisks: true
    pauseControl: true
    screenshots: true
    snapshotMemoryMiB: 32768
    uploadMiB: 256
```

Enable `screenshots` only for opt-in test captures. The Kubernetes-scheduled VMI starts paused and runs only after its layers and pointer are verified. A project volume consumes a private disk reservation. Hibernation also reserves a snapshot slot and disk space corresponding to guest RAM. The registry PVC holds these volumes and states. Wake, back up and close suspended desktops before changing the node or upgrading KubeVirt or QEMU. Cross-version, cross-architecture and cross-node resume are not guaranteed.

<a id="offline-system-disks"></a>

## Offline Windows disk copies

This optional feature needs the single-writer shared control deployment, the existing QEMU registry, a dedicated provider namespace, filesystem PVCs, enforced NetworkPolicy and Kubernetes validating admission policies. Leave it disabled on other installations. Merge the following keys into the existing values. Match the provider namespace, its service account and the installation UUID exactly.

```yaml
shared:
  enabled: true
  registryClaim: qemu-registry
  diskCopy:
    enabled: true
    namespace: goldenhoop-qemu
    providerAccount: goldenhoop-qemu
    installation: "<installation-uuid>"
```

The chart pins the helper to the verified control image digest. It runs with UID and GID 107, an empty service account, token mounting disabled and no network access. Source volumes must be readable by that identity and new filesystems must allow it to create a file. Keep the original volume read-only. Choose a storage class that can place both claims on the same node. The helper reads raw bytes and skips zero regions on the destination. A full disk can still require its entire virtual capacity. Set storage quotas and reserve space for future growth.

Check the [admission policy and binding](https://kubernetes.io/docs/reference/access-authn-authz/validating-admission-policy/) before granting the provider permission to create Pods. Scope them to the dedicated provider identity. Verify the observed generation, empty expression warnings and the Deny action. Keep the role limited to get, create and delete for Pods. A server dry run with a different command must be rejected. Allow pending copies to finish before switching images or removing the policy. Remove the role binding before disabling the guard.

Test with a disposable disk. Verify independent PVC identities, a private new version, named developer rights and revocation. Verify the helper and temporary volumes are gone when finished. Drafts, personal snapshots and saved versions stay on separate volumes. Back up those volumes together with the registry and database. A Helm rollback alone cannot reconstruct them. See [Windows version management](agent-workspaces.md#configure-a-windows-desktop-and-share-a-version).
