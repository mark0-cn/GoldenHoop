# Template publication reconciliation

Private template publication reconciliation is [integrated on main](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-worker-main-integration.json)
at source d4eacd9. [Main CI 46211098327](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-worker-main-ci-46211098327.json)
passes 959 Rust/72 SDK checks on the same 444 frozen inputs. Its
[completed checkout and owner resources are positively absent](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-worker-worktree-collection.json);
all 4003 tracked files remain in immutable main ancestry. The worker
reuses original publication/close keys, requires fresh verification and bound
native machine defaults, preserves uncertain source usage and closes losing
or cancelled versions before release. Synthetic worker/native projections
and actual SQLite tests cover reopen, late replies, invalid defaults, legacy
keys and bounded fair scheduling. Actual catalog-to-native IPC, public
DTO/grants/pages/REST/Rust/Python/CLI, independent allocation/startup, actual
template acceptance, volumes and combined M4-M6 remain required. No public
template capability is enabled.

The private worker now reconciles the immutable catalog version through its
original rootfs pin. This increment provides no public template endpoint,
allocation or startup capability. Actual catalog-to-native IPC and guest
acceptance remain separate requirements.

## Publication and closure

The worker scans Pending, Verifying, Unknown and Retiring versions. At most
two template tasks share the worker's existing global concurrency budget;
the scan rotates to give uncertain versions and later work a turn. Each
task holds its version lock, while all native IO stays outside SQLite
transactions.

Before dispatch, the worker validates the immutable definition, current
profile availability and native machine defaults. The store then checks
the original source and expected-current comparison in a transaction and
records dispatch. A changed current version causes retirement and permanent
closure of the original key, without creating a native hold for the loser.

Inspection only reconciles the original pin. An inspected Held reply does
not authorize Ready: publication calls the same idempotent pin operation
again for fresh content verification. Lost replies retain the same version,
publication identity and source reservation across database/worker reopen.
An exact, permanently Closed reply cannot publish Ready or reopen that key.

Ready publication uses the existing atomic expected-current comparison.
Cancellation during native verification and a losing publication both keep
their original retirement intent; a late Held reply cannot undo retirement.
Pre-dispatch cancellation also closes the original key before source usage
can be released, because a stale worker might still dispatch it.

Failed or missing close replies retain source usage and the running retirement
operation. Only a matching permanent Closed acknowledgement releases the
source. Stale reconciliation errors cannot regress Ready or Closed records,
or replace a completed publication's result with a retirement error.

## Bound machine defaults

New private pin requests include the complete immutable `CreateSandbox`
defaults in their request fingerprint. The identity contract checks the
source profile and image. Native preflight reuses configured resource
validation for CPU, memory minimum/maximum and MiB granularity, process
limits and TTL, and rejects unavailable features. It does not allocate a
dummy VM or reopen the source sandbox.

Earlier content-only requests omit the optional defaults field and retain
their exact encoding/fingerprint. Existing records remain readable and
closable through their original keys; they cannot acquire validated Ready
through this worker. No persisted pin is silently upgraded or rebound.
Native inspection and closure use identity checks independently of current
machine-default admission, so an invalid resource configuration cannot
strand its original content reference.

## Validation scope

[Matching frozen local checks](https://github.com/mark0-cn/GoldenHoop/blob/4bf66f1ff7c18eeb5dc9825eee62db912f629534/docs/evidence/m4-template-worker-local-validation.json)
pass on 444 inputs: Windows 378 Rust/36 SDK and Linux 559 Rust, format
and strict workspace/all-target Clippy. The owned test image is collected;
original diagnostic failure evidence is retained.

Synthetic runtime observations exercise actual worker scheduling, SQLite
transactions, independent reopen, cancellation and source deletion fences.
Pure native projection tests cover configured/prepared origins and machine
constraints. These checks prove neither actual manager IPC nor KVM content
inspection, guest boot or public template allocation.

The full M4 objective still includes public DTOs, grants, pagination and
REST/Rust/Python/CLI interfaces; independent version-to-target references;
startup task ownership and recovery; actual template acceptance; volumes;
and the final combined stage. M5 and M6 remain required.
