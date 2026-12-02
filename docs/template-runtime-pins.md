# Private template content-pin runtime boundary

The private template pin runtime bridge is [integrated on main](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-bridge-main-integration.json)
at source 56ba6df. [Main CI 46203327797](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-bridge-main-ci-46203327797.json)
passes 914 Rust/72 SDK checks on the same 435 frozen runtime inputs. Its
[completed checkout and owner resources are positively absent](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-bridge-worktree-collection.json);
all 3968 tracked files remain in immutable main ancestry. Original local
HTTP failure and unchanged focused/full retest evidence are retained. The
bridge is validated by synthetic binding tests and compilation, with actual
bridge IPC/catalog-to-native behavior still unverified. No public template
capability is enabled. Catalog transactions, normalized specs, allocations,
startup ownership, public interfaces, volumes, full M4 and M5-M6 remain required.

The [private template content-pin runtime boundary](template-runtime-pins.md)
is implemented and [locally validated](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-bridge-local-validation.json)
on 435 identical frozen inputs: Windows 356 Rust/36 SDK and Linux 536 Rust
checks, format and strict workspace/all-target Clippy. Three generic and four
native projection contracts reject crossed publication/source identities,
unverified Held replies and unconfirmed closure. Ordinary inspection grants
no fresh verification; a closed key cannot publish Ready. The owned local
test image is positively collected. These synthetic contracts do not prove
actual bridge IPC or catalog-to-native publication. The earlier 17-group
native KVM result remains bound to source af95b18. No public template capability
is enabled; catalog transactions, normalized specs, version CAS, source
reservations, allocations, startup ownership and public interfaces remain
required, together with volumes, combined M4 stage and M5-M6.

`goldenhoop-runtime` defines `RootfsPinRequest` without depending on Firecracker.
It freezes the template, immutable version, publication operation, normalized
version digest, snapshot ID, original runtime handle, complete public manifest
and private backend reference. A domain-separated fingerprint binds every field.
Only a filesystem snapshot with one canonical SHA256 disk object is accepted.
The future catalog must normalize and hash the public version spec itself;
this private request treats `version_sha256` as an opaque digest.

`RuntimeDriver` defaults pin creation, inspection and closure to unsupported.
The Firecracker adapter preflights the original installation/generation, snapshot
reference, configured image origin, architecture, runtime format and pinned
inspector before dispatch. It calls the existing authenticated native pin
operations; it neither launches a VM nor reopens an image job or source VM.

Before accepting a reply, the adapter checks its entire immutable native pin,
native manifest digest, source sandbox and generation, protected boot contract,
inspector inventory, original image and disk hash against the frozen request.
Crossed or incomplete replies fail without becoming publication or release proof.
Native holds can still exist after an unconfirmed exchange; a later catalog must
retain its source reservation while reconciling the exact original operation.

The three observation cases remain distinct:

| Result | Publication authority | Source reservation release |
| --- | --- | --- |
| Fresh verified Held | `require_verified_held` succeeds | Refused |
| Inspected Held | Refused until fresh verification | Refused |
| Exact Closed | Refused permanently | `require_closed` succeeds |

The creation call may return Closed when an earlier cancellation already spent
the key. A missing pin, malformed reply, transport error or observed Held is never
confirmed closure. An inspection claiming fresh verification, a fresh Held reply
without verification, or any Closed reply claiming verification is rejected.
Generic observations are deliberately not deserializable: saving a successful
response cannot manufacture fresh verification on restart.

The identity tests use synthetic authenticated-wire replies and nonexistent
fixture paths. They validate request/response binding, rather than native content,
actual IPC, recovery or collection. The earlier native content-pin component has
its own [17-group KVM evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-pins-46198609433-archive.json)
at source `af95b18`; those observations are not a new end-to-end test of this bridge.
Actual catalog-to-runtime publication and failure-boundary tests remain required
before public template admission.

Public catalog/schema transactions, normalized-spec validation, version CAS,
source deletion reservations, independent allocations, persistent startup task
ownership and REST/SDK/CLI interfaces remain unimplemented. This change exposes
no public template capability. Volume snapshots, final combined M4 acceptance and
M5-M6 remain required by [the roadmap](roadmap.md).
