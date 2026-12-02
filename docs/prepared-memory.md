# Prepared-image memory continuation

[Main integration](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-prepared-main-integration.json) preserves all
452 actual-gate inputs and passes897 Rust/72 SDK CI checks on428 runtime inputs.
The completed candidate checkout and its owned local resources are collected.

This increment is [accepted](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-memory-prepared-acceptance-summary.json)
on sourcedc67118 by17 actual KVM groups and897 Rust/72 SDK CI checks on428 runtime
inputs. It covers direct and rootfs-derived prepared RAM continuation, original
image/content GC, source absence, same-generation recovery, original nonce
completion/cancellation and later independent rootfs recapture. The accepted
configured-baseline memory and earlier prepared-rootfs cuts remain separately
recorded. Templates, volume snapshots and full combined M4-M6 remain incomplete.

The original prepared reference identifies the admitted image and protected
guest contract. The captured writable disk has a separate content digest. A
source journal validates the original pinned inventory and artifacts; capture
reserves that origin before effects and binds it into the immutable checkpoint
reference. The original preparation job, blob chunks and earlier rootfs content
may already be collected. Restoring never resolves a new ordinary image job.

Admission verifies the captured manifest against that original source journal,
its capture hold, exact resources and positive physical source absence. A
crossed image or stripped prepared origin fails before a target or single-use
claim is allocated. Child budgets, feature limits and nondefault network
requests retain their existing refusal paths.

Each prepared memory target stores the full sealed source manifest and a
protected boot proof. That proof binds the configured VMM, jailer and kernel,
the administrator's agent/init inventory, and the builder's exact format1 guest
configuration. The protected guest PID ceiling remains256; the restored task
keeps the source's exact resource limits. Quota uses the captured disk size.
The normal prepared-input handoff and independent rootfs-boot binding are absent.
The continuation loader still verifies and copies the actual checkpoint disk,
loads the original RAM/VMM state and enforces the permanent single-use claim.

Recovery validates that same proof and journal without reopening image content
or restarting retained commands. Later rootfs capture preserves the admitted
original prepared identity while producing a separate writable-disk digest.
Legacy configured/absent-origin restore bindings retain their serialized shape.

The targeted workflow is
[`firecracker-memory-prepared.yml`](../.github/workflows/firecracker-memory-prepared.yml),
dispatched through the guest-barrier workflow's `prepared-memory` component.
It requires17 actual groups: the basic guest checks plus direct and rootfs-derived
prepared sources, original-image GC, source absence, public/private cross-image
refusal, two new memory targets, SDK/CLI retries, manager/worker SIGKILL at
two-VM capacity, original RAM nonce completion and cancellation, later rootfs
recapture, and positive collection of every original owner and backing object.
Fixture preflight establishes syntax and interface consistency only.

The design preserves the upstream Firecracker
[snapshot backing-file lifetime and disk-management requirements](https://github.com/firecracker-microvm/firecracker/blob/eaf83bb718a559d324613d566eaf776b31a62340/docs/snapshotting/snapshot-support.md).
Memory backing remains pinned until the restored native target is physically
collected; a completed HTTP operation or missing process alone cannot release it.
