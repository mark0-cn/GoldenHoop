# Kubernetes GPU allocation

**Physical NVIDIA GPU acceptance was pending at the M6 merge.** The
request, durable record and Kubernetes admission paths are in `main`
for validation. The worker advertises `gpu` only after its configured
pool passes a live probe. Project-level acceptance and stable release
also require [signed hardware evidence](#signed-evidence-for-release).

[OpenSandbox at its pinned reference revision](https://github.com/opensandbox-group/OpenSandbox/blob/8af823ed83f71209772d334df73626f90dd72496/server/opensandbox_server/services/k8s/provider_common.py#L47-L119)
translates a positive GPU count to the NVIDIA extended resource. GoldenHoop
takes an optional `gpu_count` from 1 to 16. A deployment can set a smaller
maximum. An omitted count keeps the CPU-only request unchanged. A sandbox
response records what was requested; it is not evidence that devices were
attached.

The target deployment uses administrator-approved Linux GPU nodes,
the NVIDIA device plugin, and a pinned gVisor RuntimeClass with
[`nvproxy`](https://gvisor.dev/docs/user_guide/gpu/). The operator can
translate only the original count to identical
[`nvidia.com/gpu` requests and limits](https://kubernetes.io/docs/tasks/manage-gpus/scheduling-gpus/)
on the workload container. It rejects a changed allocation, runtime
class or resource count. The public API takes neither a device identifier
nor a host path. This first deployment plans to validate full GPU devices
assigned by the plugin and omit GPU sharing modes. It requires a CDI
configuration in which CPU-only workloads, the guard and other containers
receive no devices.

The intended opt-in uses `gvisorNvidia.maxDevices` in a dedicated scope.
The installed, UID-pinned RuntimeClass must have the selector
`goldenhoop.io.node-restriction.kubernetes.io/nvidia-gpu: "true"`.
Require Kubernetes [Node authorization and NodeRestriction](https://kubernetes.io/docs/concepts/scheduling-eviction/assign-pod-node/#node-isolation-restriction)
and let the administrator label the approved nodes. Both CPU-only and
GPU probes in that scope use the same pool. Set up a fresh scope or drain
the original scope before changing the runtime class or its GPU policy.
The generated Pod and allocation policies must be installed with the
matching PodAllocation CRD before admission.

The [Kind API receipt](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/kubernetes-nvidia-admission-kind.json)
records the packaged operator check's shared verifier against v1.36.4.
It admits the exact gated GPU Pod and the zero-device Pod. The API
rejects counts above scope and a device assigned to the init guard.
If Kubernetes accepts a Pod with fewer devices as a valid Pod shape,
the operator refuses to remove the scheduling gate for that changed
allocation. Neither the Pods nor their allocation records are stored
by the server-side dry-run.

The opt-in `nvidia-agent` target in the agent Dockerfile installs
`/usr/local/libexec/goldenhoop-nvidia-probe` from this source on Linux
x86-64 with glibc. Pin the resulting image digest as the scoped agent
image. The probe uses the fixed CUDA library supplied by NVIDIA CDI. Use
`cdi-cri` device assignment and leave `CUDA_VISIBLE_DEVICES` unset so an
environment filter cannot hide extra devices from the check.

Build the image for a known source revision; the full workspace test
suite runs separately at stage acceptance:

```sh
docker build --platform linux/amd64 --target nvidia-agent \
  --build-arg VALIDATE_WORKSPACE=0 -f images/agent/Dockerfile \
  -t "$GOLDENHOOP_NVIDIA_IMAGE" .
```

The [CPU packaging check](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/gpu-nvidia-image-cpu-validation.json)
ran the image as UID/GID 1000 on a read-only runc container with no network
or GPU device. The image returned a zero-device receipt and refused a
one-device request. Its local image tag and test containers were removed.

The probe takes `--devices <count> --challenge <32 lowercase hex digits>`.
On a positive request it checks the numbered NVIDIA character devices,
enumerates CUDA, and runs a small kernel for each device. A readback must
replace a different value written into device memory before the launch.
Every CUDA allocation, module and context must close before the process
reports the challenge and per-device results. The procedure follows the
[NVIDIA Driver API sample](https://github.com/NVIDIA/cuda-samples/blob/master/cpp/0_Introduction/vectorAddDrv/README.md)
of launching and synchronizing a kernel before validating its copied
result. A count of zero checks that no NVIDIA device entries are exposed.
The negative and count-change cases ran in an isolated Linux container
without GPU devices. The positive hardware path still needs a live gate.

Run the private check from a Linux x86-64 machine with the dedicated
installation's runtime configuration and credentials. At stage
acceptance, use the checker from the candidate Kubernetes package
after verifying the archive and its member checksums:

```sh
"$GOLDENHOOP_KUBE_BUNDLE/bin/goldenhoop-kube-nvidia-check" \
  --config /path/to/acceptance-runtime.json \
  --installation "$GOLDENHOOP_INSTALLATION_ID" --node "$GOLDENHOOP_GPU_NODE"
```

For development, build the same program with
`cargo build --locked -p goldenhoop-kubernetes --features runtime --bin goldenhoop-kube-nvidia-check`.

Use one approved node on an otherwise idle pool. Set `maxDevices` to the
number of full GPUs the device plugin offers on that node, and make the
pinned guard and agent images available before the check. Use PostgreSQL
directly or through a session pooler; the check holds an advisory lock on
one database session for its entire run.

The tool runs a zero-device control, a computation on every requested
GPU, and a second allocation of the same device set. Each trial uses a
new sandbox and execution ID. It verifies the CUDA challenge through the
original Pod's authenticated agent. Before starting the next trial it
requires a durable acknowledgement that the original Pod was removed and
its bound workload exited. The output is a JSON receipt tied to the
installation, node, source image and original runtime identities.

An interrupted trial leaves its original record fenced. A later run
refuses to proceed while that record is unexpired and unsettled. The
active installation's expiry handler or the next check can collect it
after expiry. Keep the scope and its node routes in place until collection
is confirmed. A manual check does not change the running worker's public
capabilities.

To opt in to new public GPU allocations, set `nvidiaAcceptanceNode` in
the Kubernetes runtime configuration to the approved node's exact name.
That node must have an authenticated route and be the only node in this
dedicated NVIDIA pool. On startup, the gVisor worker adds `gpu` to the
profile only after normal readiness and the full NVIDIA check succeed.
A failed check leaves the CPU profile usable; a request that needs a GPU
is refused. Use the private check to diagnose the cause. The worker also
requires a public GPU workload's original bound agent to be on that
configured node before it reports readiness or routes commands.

The check needs the full pool free at startup. If there are public GPU
reservations that have not settled, the worker skips the full-pool check
and can recover those workloads through the original journal bindings.
New GPU admissions remain disabled on that worker. After collection,
restart it to verify the idle pool and advertise new GPU admission.
Keep the original scope and node configuration through collection.

The deployment gate must record all of the following with the original
allocation, Pod, container and runtime identities:

1. The pinned test workload can see exactly the assigned devices and
   completes a CUDA computation with checked output. A workload with no
   request sees no GPU.
2. Invalid counts, unsupported profiles, and changed resource bindings
   fail before use. Unavailable devices do not cause a runtime change.
3. Deletion confirms collection and makes the original capacity available
   again. Exercise restart and delayed responses separately to verify that
   they retain or refuse the original allocation rather than replacing it.

Before releasing GPU support, run the gate on the exact candidate and
verify the public profile and authenticated sandbox lifecycle on that
deployment too. Keep the candidate archive SHA-256, checker SHA-256,
candidate source revision, pinned probe image digest and hardware
report together. Metadata tests, image checks without devices, and
server-side dry runs cannot satisfy the hardware gate.

### Public API lifecycle receipt

On the Linux x86-64 host running the dedicated installation, start the
API and worker with `goldenhoopd` from the verified candidate archive.
Wait for the worker to finish startup acceptance and leave the tested
GPU pool idle. Run the contract from the candidate source checkout with
Python 3.11 or newer:

```sh
python3 -B tests/kubernetes_nvidia_public_contract.py \
  --archive "$GOLDENHOOP_KUBE_ARCHIVE" --bundle "$GOLDENHOOP_KUBE_BUNDLE" \
  --revision "$GOLDENHOOP_CANDIDATE_REVISION" \
  --api-url http://127.0.0.1:8080 --api-pid "$GOLDENHOOP_API_PID" \
  --worker-pid "$GOLDENHOOP_WORKER_PID" --token-file "$GOLDENHOOP_TEST_TOKEN_FILE" \
  --runtime-config "$GOLDENHOOP_KUBE_CONFIG" --installation "$GOLDENHOOP_INSTALLATION_ID" \
  --node "$GOLDENHOOP_GPU_NODE" --image "$GOLDENHOOP_NVIDIA_IMAGE_DIGEST" \
  --report "$GOLDENHOOP_GPU_REPORT"
```

Use the API's actual loopback port and the image reference with its
registry SHA-256 digest. The account running the contract must be able
to read the API and worker process information in `/proc`. The program
checks the candidate archive, unmodified acceptance source and running
binary digests, confirms the API process owns the listener, and requires
the private hardware check before sending public GPU requests.
It executes the zero-device control and two separate GPU allocations
through the public API. For each it verifies command completion and
output, original Pod and runtime identity, durable native collection,
and a delayed create replay that cannot reopen the collected sandbox.
It also checks invalid device counts and refusal when the request's
feature ceiling excludes GPU. A failure attempts to collect only the
sandboxes marked for its run, and writes no passing report.

This receipt covers the public lifecycle on that installation. Gather
the recovery and admission receipts too before the GPU release.

### Device exhaustion and worker recovery receipt

Use the same dedicated installation and verified archive. Start only
the candidate API before this run; the contract starts and stops its
own worker processes. Provide their S3 artifact settings through the
normal worker environment and the PostgreSQL URL through its private
file. The observer kubeconfig needs read access to the original namespace,
its Pods and its PodAllocation objects.

```sh
python3 -B tests/kubernetes_nvidia_recovery_contract.py \
  --archive "$GOLDENHOOP_KUBE_ARCHIVE" --bundle "$GOLDENHOOP_KUBE_BUNDLE" \
  --revision "$GOLDENHOOP_CANDIDATE_REVISION" \
  --api-url http://127.0.0.1:8080 --api-pid "$GOLDENHOOP_API_PID" \
  --token-file "$GOLDENHOOP_TEST_TOKEN_FILE" --postgres-url-file "$GOLDENHOOP_POSTGRES_URL_FILE" \
  --runtime-config "$GOLDENHOOP_KUBE_CONFIG" --installation "$GOLDENHOOP_INSTALLATION_ID" \
  --node "$GOLDENHOOP_GPU_NODE" --image "$GOLDENHOOP_NVIDIA_IMAGE_DIGEST" \
  --observer-kubeconfig "$GOLDENHOOP_OBSERVER_KUBECONFIG" --kube-context "$GOLDENHOOP_KUBE_CONTEXT" \
  --report "$GOLDENHOOP_GPU_RECOVERY_REPORT"
```

The contract fills the pool and confirms that a second request retains
its guarded runtime and device count. Kubernetes must report the second
Pod as unschedulable for lack of GPU, with no assigned node or running
container. The contract cancels the waiting request and confirms both
original Kubernetes objects are gone before it tries a delayed replay.

With the original holder still using the full pool, the contract kills
only the worker it launched and starts a replacement from the same
candidate. It checks that the API process stayed put, that new GPU
requests are refused, and that a new command on the recovered sandbox
sees the original Pod, container, runtime and GPU UUIDs. Once it
confirms original collection, it starts a clean worker and checks
device reuse through a fresh public allocation. The contract stops its
own worker at the end and writes a passing receipt only if collection
and process exit are confirmed.

### Installed admission receipt

Use the writer identity from the candidate runtime configuration
and the operator service account's kubeconfig for the same dedicated
namespace. The command requires a certificate-verified server and
runs the real admission chain through server-side dry-runs:

```sh
"$GOLDENHOOP_KUBE_BUNDLE/bin/goldenhoop-kube-operator" verify-nvidia-admission \
  --scope "$GOLDENHOOP_KUBE_SCOPE" \
  --writer-kubeconfig "$GOLDENHOOP_WRITER_KUBECONFIG" \
  --operator-kubeconfig "$GOLDENHOOP_OPERATOR_KUBECONFIG"
```

The verifier checks the approved scope, pinned image and node pool,
checks rejection of GPU limits above scope and devices on the init
guard, and confirms that missing or lowered device counts cannot pass
the original scheduling gate. It checks the two temporary object names
afterward and records that no object was persisted.

### Signed evidence for release

Use a dedicated Linux x86-64 GPU installation with the exact verified
release candidate's Kubernetes archive. Keep the lab's private Ed25519 signing key in
the lab. Configure the corresponding public key as the repository
variable `GOLDENHOOP_NVIDIA_LAB_PUBLIC_KEY` (the `ssh-ed25519` type and
base64 key, without the trailing comment). GitHub needs the public key
and report; it does not need Kubernetes or artifact-store credentials.

The lab stage configuration is a JSON object containing the same inputs
as the recovery and admission contracts: `archive`, `bundle`,
`runtime_config`, `token_file`, `postgres_url_file`, `observer_kubeconfig`,
`operator_kubeconfig` (absolute paths),
`installation`, `node`, `api_url`, `image`, `kube_context` (strings) and
`api_pid` (the running candidate API's PID). Leave the worker stopped
before running the stage. The script starts and collects its own
workers across both runtime contracts. It runs the packaged operator's
admission check first, using the scope and writer kubeconfig passed to
the worker. Provide artifact settings via the worker's environment.

```sh
python3 -B tests/run_nvidia_stage.py --config "$GOLDENHOOP_NVIDIA_STAGE_CONFIG" \
  --repository "$GOLDENHOOP_REPOSITORY" --revision "$GOLDENHOOP_CANDIDATE_REVISION" \
  --stage-run "$GOLDENHOOP_ACCEPTANCE_RUN" --stage-attempt "$GOLDENHOOP_ACCEPTANCE_ATTEMPT" \
  --output "$GOLDENHOOP_GPU_REPORT"
ssh-keygen -Y sign -f "$GOLDENHOOP_NVIDIA_LAB_KEY" \
  -n goldenhoop-nvidia-stage-v1 "$GOLDENHOOP_GPU_REPORT"
python3 -B tests/nvidia_stage_report.py --report "$GOLDENHOOP_GPU_REPORT" \
  --signature "$GOLDENHOOP_GPU_REPORT.sig" --version "$GOLDENHOOP_VERSION" > "$GOLDENHOOP_RELEASE_INPUTS"
```

Sign only a report from a completed hardware run. The stage records
server-side admission, the private and public GPU lifecycles, scheduler shortage, original
worker recovery and device reuse. It links those observations to
the candidate checkout, archive, checker, pinned image and Acceptance attempt.
The pack command defaults to a verification-only dispatch:

```sh
jq '.validate_only |= tostring' "$GOLDENHOOP_RELEASE_INPUTS" |
  gh workflow run release-linux.yml --ref main --json
```

To publish that same candidate, set `validate_only` to `false` in the
verified dispatch input and run it again. A replacement archive, stale attempt, unsigned
or changed report, different lab key, or missing positive CUDA result
does not satisfy the release verification.
