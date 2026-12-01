# Kubernetes GPU allocation

The initial candidate supports the request and durable record shape on
the GPU development branch. The `gpu` capability stays unavailable
until Kubernetes allocation, runtime isolation and physical device
cleanup pass an actual NVIDIA GPU gate.

[OpenSandbox at its pinned reference revision](https://github.com/opensandbox-group/OpenSandbox/blob/8af823ed83f71209772d334df73626f90dd72496/server/opensandbox_server/services/k8s/provider_common.py#L47-L119)
translates a positive GPU count to the NVIDIA extended resource. GoldenHoop
takes an optional `gpu_count` from 1 to 16. A deployment can set a
smaller maximum. An omitted count keeps the
CPU-only request unchanged. A sandbox response records what was requested;
it is not evidence that devices were attached.

The target deployment uses administrator-approved Linux GPU nodes,
the NVIDIA device plugin, and a pinned gVisor RuntimeClass with
[`nvproxy`](https://gvisor.dev/docs/user_guide/gpu/). The operator will
translate only the original count to identical
[`nvidia.com/gpu` requests and limits](https://kubernetes.io/docs/tasks/manage-gpus/scheduling-gpus/)
on the workload container. It will reject a changed allocation, runtime
class or resource count. The public API takes neither a device identifier
nor a host path. This first deployment plans to validate full GPU devices
assigned by the plugin and omit GPU sharing modes. It requires a CDI
configuration in which CPU-only workloads, the guard and other containers
receive no devices.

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
