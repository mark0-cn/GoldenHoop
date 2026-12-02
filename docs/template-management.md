# Template catalog management

Public [allocation from an explicit immutable version](template-allocations.md)
uses the separate `template_use` grant and original target-scoped reads.
The later [public native startup acceptance](development/storage.md#template-publication-and-startup) passes19 actual
groups for allocation, original task identity/lifecycle and retained RAM recovery.
Current protected probes are mandatory. Volumes and combined M4-M6 remain required.
The catalog-only checkpoints below retain their original scope and do not replace
that allocation/startup evidence.

## Catalog-only acceptance history

Actual public catalog/native management is [accepted at source291d426](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-catalog-native-acceptance.json).
[Corrected KVM run46217757546](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-catalog-native-46217757546-archive.json)
passes all 15 groups, including nine public catalog groups, with 479 Git-exact
hardware inputs and the same 455 runtime inputs as [CI977 Rust/80 SDK](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-catalog-probe-main-ci-46217640264.json).
Native default preflight, public grants/retries/current CAS, original-key
cancellation/retirement and worker/manager SIGKILL recovery after source/image
GC are proven. Five original native pin keys remain permanently closed;
five generations (four original plus one positively collected basic worker
profile probe), one probe target reference and three disks have confirmed
collection. The original failed gate remains retained. This accepts catalog
management only: template allocation/startup, volumes and combined M4-M6
remain required, with no template execution capability advertised.

The [first actual gate](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-catalog-native-46215771433-archive.json)
passed six public groups before a recovery inventory assertion failed; physical
collection completed. The [diagnosis](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-catalog-probe-recovery-diagnosis.json)
and [corrected preflight](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-catalog-probe-recovery-preflight.json)
preserve that failure and distinguish unchanged manager recovery from the one
positively collected basic profile-probe VM created by worker startup with spare
capacity. No production runtime input changed. That preflight predates the corrected native acceptance recorded above;
this does not grant template allocation or startup authority.

Public template catalog management is [integrated on main](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-public-main-integration.json)
at source 594ef5d. [Main CI 46215647833](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-public-main-ci-46215647833.json)
passes 977 Rust/80 SDK checks on the same 455 frozen inputs. Its
[completed checkout and owner resources are positively absent](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-public-worktree-collection.json);
all 4032 tracked files remain in immutable main ancestry. Public DTOs,
explicit global template grants, typed operation authorization, bounded pages,
exact retries and REST/Rust/Python/CLI management are implemented. Five HTTP/
SQLite, three Rust SDK, one actual CLI and four Python contracts cover lost
replies, UUID collisions, redaction, legacy keys, pages and confirmed closure.
Windows socket fixture source review and delayed-header verification, initial
failures and corrected checks remain retained. Native IPC was unverified at that software-only checkpoint. Independent
version-to-target references, allocation/startup, actual template instance
acceptance, volumes and combined M4-M6 remain required. No template execution
capability is advertised.

Catalog management provides stable template IDs, immutable rootfs versions,
asynchronous publication and confirmed retirement. It does not allocate a
sandbox from a template. Independent target references, allocation, startup
task ownership, the actual template gate and volumes remain required for M4.
No template execution capability is advertised. Actual catalog-to-native IPC
and guest acceptance remain unverified by the synthetic checks below.

## Authority and resources

API keys require the explicit `templates` permission, ordinary `read` or
`write` for the method, and `resources: "all"`. A source-sandbox grant does
not confer template management or new-target creation authority. Bootstrap
administrators retain management access. Reading a template operation also
requires global template read authority; the stored operation kind is checked
before generic sandbox/artifact UUID lookup, including colliding resource IDs.

Public DTOs include the catalog/version IDs, public sandbox defaults,
publication/retirement operation IDs and an opaque `version_sha256`. That
server computes that digest from the complete frozen envelope, including its
provenance. Native source handles, reference objects,
profile ceilings and receipts remain host-side. Public template errors carry
safe descriptions and error codes; private backend diagnostic text is omitted.

| Method | Path | Result |
| --- | --- | --- |
| POST | `/v1/templates` | `TemplateCreated` |
| GET | `/v1/templates` | `TemplatePage` |
| GET | `/v1/templates/{id}` | `Template` |
| DELETE | `/v1/templates/{id}` | Retirement `Operation` |
| POST | `/v1/templates/{id}/versions` | `TemplateVersionCreated` |
| GET | `/v1/templates/{id}/versions` | `TemplateVersionPage` |
| GET | `/v1/templates/{id}/versions/{version}` | `TemplateVersion` |
| DELETE | `/v1/templates/{id}/versions/{version}` | Retirement `Operation` |

Mutation requests require `Idempotency-Key`. Collections accept `after` and
`limit` (1..1000); a continuation is the last returned UUID. Version pages
remain bound to their requested template. Unknown/duplicate query fields and
nil cursors are refused. Names are trimmed bounded labels; UUIDs carry identity.

## Publication and recovery

Create a catalog with `{"name":"my-template"}`. Publish a version with a Ready
released rootfs snapshot, a definition and the expected current version:

```json
{
  "snapshot_id": "<snapshot UUID>",
  "definition": {
    "defaults": {
      "profile": "local-firecracker",
      "image": "<exact original source image>",
      "resources": {"cpu_millis": 1000, "memory_bytes": 268435456, "pids": 64},
      "ttl_seconds": 300
    }
  },
  "expected_current": null
}
```

`null` requires an empty current pointer. To publish a successor, supply the
current version UUID explicitly. The server freezes intent and reserves source
usage before native dispatch. Publication returns 202; native machine preflight
and fresh original-pin content verification are required before Ready. Unsupported
startup, feature changes or memory-snapshot sources are rejected. Pending or
Unknown is not a usable build or confirmed cleanup.

After transport loss or an observation deadline, retry the exact request with
the same key. The server returns the original version and operation before
consulting mutable worker availability. It never replaces the expected current,
source or native key with newly discovered intent. A changed request under the
same key conflicts. A losing current-version comparison retains its own close
work; a late Held reply cannot undo retirement.

Retirement records intent and clears any current pointer owned by that version.
Do not infer collection from a DELETE response or transport failure. Await the
operation and read `TemplateVersion.state == "closed"` or
`Template.state == "retired"`. A missing/failed native close reply retains source
usage until the original permanent closure is confirmed. Earlier private
content-only versions appear as `legacy_unverified`, including an earlier
successful content-only publication; their original keys remain readable and
closable without being rebound or projected as validated Ready.

## Clients

Rust `Client` and synchronous/asynchronous Python clients provide
`create_template`, `template`, `list_templates`, `publish_template_version`,
`template_version`, `list_template_versions`, `retire_template` and
`retire_template_version`. Python exports `CreateTemplate`, `TemplateSpec` and
`PublishTemplateVersion`. Keep the caller's key across uncertain requests.
Retirement methods return operations; they do not implicitly delete a source
sandbox or allocate/terminate template instances.

CLI commands are under `goldenhoop templates`: `create`, `get`, `list`,
`publish --request <JSON file>`, `version`, `versions`, `retire` and
`retire-version`. Mutations print their key before dispatch and identities after
admission. Publication/retirement waits check the final resource in addition to
the operation; `--no-wait` returns the accepted intent. Observation timeout
does not cancel the original operation.

## Validation

Targeted synthetic tests cover five actual HTTP/SQLite boundaries, three Rust
SDK wire contracts, actual CLI refusal of unconfirmed closure, and four Python
SDK contracts including lost replies and cancelled acceptance.
[Matching frozen local checks](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-public-local-validation.json)
pass 387 Rust/40 SDK on Windows and 568 Rust on Linux, format and strict
workspace/all-target Clippy on 455 inputs. The owned image is collected. The initial nonexistent sandbox-grant fixture,
test-only missing import and accepted-stream mode diagnostics are retained and corrected.
The CLI mock uses an acceptance-synchronized delayed-header probe after reviewing
Rust/socket2 and Winsock behavior. No actual
manager IPC, content inspection or KVM guest acceptance is claimed here.

The full M0-M6 roadmap remains unchanged, including independent template
allocation/startup, volumes, combined M4 acceptance and M5-M6.

The `template-catalog` case in [CI acceptance](development/verification.md#what-acceptance-covers)
has a [source-bound fixture preflight](https://github.com/mark0-cn/GoldenHoop/blob/413c1f4de2c6ef609c2ba2b92ae51f5535237594/docs/evidence/m4-template-public-catalog-native-refined-preflight.json):
nine catalog cases plus the retained six basic guest groups. It drives the public
API/SDK/CLI through native machine refusal, original pin publication, current
comparison, cancellation, source/image GC, worker/manager SIGKILL and confirmed
retirement. Syntax, dependency/refusal and workflow checks do not prove actual
KVM behavior. A successful original run with matching inputs and positive
collection is still required. This gate does not allocate template instances
or validate startup, volumes or the complete M4 stage.
