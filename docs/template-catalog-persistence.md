# Private immutable template catalog persistence

Private template catalog persistence is [integrated on main](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-main-integration.json)
at source 14c8517. [Main CI 46207697666](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-main-ci-46207697666.json)
passes 936 Rust/72 SDK checks on the same 442 frozen inputs. Its
[completed checkout and owner resources are positively absent](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-worktree-collection.json);
all 3991 tracked files remain in immutable main ancestry. The failed
migration fixture is corrected and collected; original failure evidence and
the Windows returned-error database preservation test are retained. This is
private schema23 persistence and synthetic backend binding evidence. Actual
catalog-to-native behavior, native machine-spec validation, public interfaces/
grants/pages, allocation/startup, the template hardware gate, volumes and full
M4-M6 remain required. No public template capability is enabled.

This private Rust/SQLite increment has [matching local checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-local-validation.json)
for442 frozen inputs, Windows367 Rust/36 SDK and Linux547 Rust tests.
There is no public template route, SDK method, capability or allocation flow.
The runtime bridge has [separate source-bound CI evidence](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-bridge-main-integration.json);
actual catalog-to-native publication remains unverified.

`TemplateDefinition` contains ordinary sandbox defaults and an optional startup
command. The initial persistence boundary explicitly refuses startup until task
ownership, parallel ordinary commands and independent descendant collection are
implemented and actually tested. The full startup requirement remains part of M4.
Child budgets, feature-limit changes and nonisolated networks also remain refused
by this native-content increment.

Publication freezes the entire original public snapshot manifest, runtime handle,
private backend reference, sandbox defaults and validated profile ceiling. A
domain-separated hash of that normalized envelope becomes the native pin's
`version_sha256`. The source must be a Ready rootfs capture with a released source
fence and retained content. Memory snapshots are never converted into rootfs
sources. The caller cannot substitute a rediscovered VM generation or image job.
None of the private stored resource types is serializable as a public response.

Schema 23 contains stable `templates` and permanent `template_versions` records.
Template names are trimmed, bounded UTF8 labels; stable UUIDs carry identity.
Each version fixes its publication operation, source, normalized definition,
native pin request, complete request fingerprint and expected current version.
SQL triggers prevent intent mutation, reopening closed versions and reopening a
retired catalog. Old version identities and closure metadata remain spent.

Every source admission, publication, retirement and source deletion uses an
immediate SQLite transaction. Source usage is reserved before the worker can
dispatch a native call. Snapshot deletion checks that reservation in the same
transaction; begin/completion collection also recheck references. A SQL trigger
rejects a direct collecting/collected transition while a version retains usage.
This backstop also protects a connection that was opened before migration.
An old-release executable has not been run against this schema.

| Stored phase | Source usage | Transition authority |
| --- | --- | --- |
| Pending | Retained | Original dispatch or retirement |
| Verifying | Retained | Exact fresh verified Held reply |
| Unknown | Retained | Original-operation reconciliation or retirement |
| Ready | Retained | Verified publication and successful current-version CAS |
| Retiring | Retained | Exact permanent Closed acknowledgement |
| Closed | Released | Exact replay only; never reopen |

Ready here is a private persisted content-publication state, not a claim of a
fully validated public template build. Before exposing templates, the worker must
validate native machine constraints and supported startup/feature behavior, bind
that validation to the immutable spec and exercise the complete actual flow.
Current profile availability and resource limits must still be checked for every
new allocation, alongside the fixed version ceiling.

Two publications can reserve the same expected parent. Only one current-version
SQL comparison can succeed. A loser remains Retiring with its own original pin
and a failed publication operation until permanent closure is acknowledged.
A repeated successful reply for an older version never rewinds the current
pointer. Retiring one old version does not clear another current version.

Cancellation retains source usage even if dispatch was never acknowledged.
The native preemptive tombstone is necessary because a stale waiter can still
send its old request. Missing pins, errors, inspected Held records or failed
operations are not closure. Retiring a whole catalog first closes new admission
and waits for every original version close before its operation succeeds.

There are 1024 lifetime catalog records, 8192 lifetime version records and 128
active source reservations. Closed history does not consume the active limit;
retirement without positive closure still does. Native quotas remain independently
enforced. Row reads recompute both hashes and validate column/operation identities;
changed or corrupt records keep their reservations rather than imply release.

Before adding public allocation, retirement must also retain the native version
hold until every already accepted target has its independent materialization
acknowledgement or permanent original-target cancellation. No allocation is
implemented by this module. Target sandbox and startup execution IDs must be
fresh and durable; existing memory continuation rules remain separate.

Local tests use actual SQLite concurrency, database reopen, schema22 migration
and temporary-directory collection with synthetic backend acknowledgements.
They cover source deletion races, same-parent publication, cancelled undispatched
keys, lost replies, inspected/foreign observations, immutable/corrupt records,
128-reference quota and late older replies after a successor publication.
They are not actual native pin, content, IPC, guest or collection evidence.

The publication/source-deletion races use independently opened single-connection
pools, matching the API/worker database boundary. Legacy migration fixtures remove
both schema22 and schema23 additions before replaying old upgrades. Initialization
errors now await the failed private pool's rollback and closure before returning,
as recommended by [SQLx 0.9.1](https://docs.rs/sqlx/0.9.1/sqlx/struct.Pool.html#method.close).
A Windows test immediately renames the preserved database after both an
unsupported schema and a real DDL migration failure, then verifies original
installation/schema data. The earlier failed fixture and its diagnostic SQLite
files have a [separate positive collection receipt](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-catalog-failed-fixture-collection.json).

Worker orchestration and native spec validation, public projections and global
grant checks, cursor pages, REST/Rust/Python/CLI, independent allocation, startup
ownership and the actual template acceptance gate remain required. Volume
snapshots, final frozen-source M4 stage and M5-M6 in [the roadmap](roadmap.md)
remain incomplete.
