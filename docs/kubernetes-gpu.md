# Kubernetes GPU allocation

The GPU development branch supports the request, durable record and
Kubernetes admission shapes. The `gpu` capability stays unavailable
until Kubernetes allocation, runtime isolation and physical device
cleanup pass an actual NVIDIA GPU gate.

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

A real Kind API server accepted the original two-device allocation and
Pod in dry runs. It refused an over-limit allocation and assigning a
device to the init guard. The operator's readback rejects a Pod whose
device request was removed. No allocated Pods or fixtures remained. This
exercise used no GPU-enabled kubelet.

The deployment gate must record all of the following with the original
allocation, Pod, container and runtime identities:

1. The pinned test workload can see exactly the assigned devices and
   completes a CUDA computation with checked output. A workload with no
   request sees no GPU.
2. Invalid counts, unsupported profiles, and changed resource bindings
   fail before use. Unavailable devices do not cause a runtime change.
3. Restart and delayed responses retain or refuse the original binding as
   appropriate, and deletion confirms collection and makes the original
   capacity available again.

The public capability may be exposed on a scoped deployment only after
those checks run against actual hardware. Metadata tests and server-side
dry runs cannot satisfy this gate.
