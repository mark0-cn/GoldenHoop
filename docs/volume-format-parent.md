# Trusted volume formatter parent

The Rust `goldenhoop_images::volume::VolumeFormatter` invokes the isolated data
formatter and returns an independently verified private file descriptor. This
implements a prerequisite for native volume provisioning. It does not implement
the native backing store, VM drives, guest mounts, volume snapshots/restores or
public volume interfaces. No volume capability is enabled.

The caller must hold its permanent exclusive native backing lease, supply a new
empty root-owned local regular file, and synchronously persist every state update
in its original protected journal. The formatter neither creates caller-selected
host paths nor supplies that outer lease, quota or provider ownership. Its
installation/volume/generation/creation/profile/capacity binding comes from the
complete managed-volume request; it also pins the immutable builder image,
runtime and tool inventory. Development runc requires explicit host opt-in.

The parent verifies the actual image and container configuration. The shared
immutable-placement helper preserves the existing rootfs inspector's expected
container, labels, mounts and Moby default normalization. Only an absent original
formatter namespace may start a new operation; Docker's reuse of a named volume
does not permit silent adoption. The never-started seeder uploads the fixed typed
request and is removed before the formatter starts. Only the original live
PID/start identity, physical cgroup limits and private stdin authorization permit
filesystem tools to run. Workloads receive no daemon socket, host credentials,
arbitrary path or host cgroup handle.

Tool success and stream EOF do not publish a host disk. The parent waits for the
actual zero exit, validates the complete result, reads fixed owner/manifest/disk
archive entries, checks the original request and exact content length/hash, syncs
and seals the original output inode, and independently reads it back. Descriptor
writes finish before the next await; dropping the future leaves no detached Rust
file writer. Local output must remain root-owned, single-linked and on a supported
kernel filesystem. The final read-only seal binds its inode, mount, content and
change time.

The non-deserializable `VerifiedVolumeDisk` is returned only after positive
container/named-volume and original process/cgroup collection. Reopening a saved
success rechecks actual provider/host absence plus the original sealed inode and
whole-file content. A report, phase string or same-content replacement file
cannot supply that descriptor.

Every create/start/authorization/copy is journaled before its effect. Recovery
requires original actor absence and never reauthorizes or reformats. A positive
matching late-created object can acknowledge the original lost response and be
collected. Read-side absence cannot settle an uncertain create. Unknown effects,
missing host receipts and collection failures retain their original identities;
partial caller-owned output remains for the outer backing collector. A Rust
caller can abort a dropped original future while retaining its exclusive borrow
and lease. Existing unexpected objects are preserved and keep collection
unconfirmed until their original owner resolves them.

## Validation and remaining acceptance

[Final local software checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-local-validation.json)
pass 444 Windows Rust / 43 SDK and 351 GNU component cases on 496 matching product
inputs, with workspace format, strict all-target lint and unchanged public schema.
The 25 image-orchestration cases included in the GNU total contain seven new
parent/file/serialization/envelope boundary cases. Their provider observations
remain synthetic. Initial compiler failures and the earlier pre-refusal source
snapshots remain separate evidence. All three local check images are collected;
useful build/vendor caches are retained.

[Windows/Ubuntu CI](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-ci-46263319562.json) at
d65d77f also passes 1,114 Rust / 86 SDK checks, strict all-target lint, format and
static guest ABI/musl checks on those 496 Git-exact inputs. The
[accepted scope](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-software-acceptance.json) is
private parent software. The subsequent corrected original
[actual run 46265533646](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-46265533646-archive.json)
passes all eight runsc/fault groups with positive original resource and fixture
collection. [CI 46265510087](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-ci-46265510087.json)
passes the same 1,114 Rust / 86 SDK checks on the workflow-corrected source.
[Component acceptance](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-actual-acceptance.json)
binds both results. The earlier failed auxiliary-receipt run is preserved.

The [actual Linux contract](../tests/volume_format_parent_contract.py) uses the
real Rust parent, real runsc and the real Docker daemon. Its eight actual groups
cover independent handoff, same-byte/different-inode refusal, existing namespace
preservation, original parent SIGKILL before authorization and after output seal,
lost create ACK adoption, changed tools and explicit development-runtime refusal.
The owner-private response proxy holds actual API boundaries without editing the
journal or synthesizing an ACK. A [dedicated workflow](../.github/workflows/volume-format-parent.yml)
builds the parent and formatter from the same immutable source. That original passing run establishes this private parent contract only;
native persistent-volume and KVM drive/mount acceptance remain separate.

The [upstream review](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-volume-format-parent-upstream-review.json)
checks the installed Bollard 0.21.1 source for the private Unix transport and
GitHub's default-branch dispatch/path-filter rules. Documentation/evidence-only
pushes skip redundant software CI; PR checks retain their original trigger.
The complete M4 stage, native volume implementation and full M5-M6 requirements
in [roadmap.md](roadmap.md) remain required.
