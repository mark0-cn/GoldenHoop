# M6 installation and release gate

## Prepare and publish a version

On a clean, up-to-date `main`, run the version tool with the next version
without the `v` prefix. It updates the Cargo workspace, internal dependencies,
lockfile, Python SDK, API specification and release notes, then opens a
release preparation PR. The native image builder keeps its independent
on-disk tool version. The tool verifies and records the previous GitHub
release manifest for the SDK compatibility test when one is available.

```sh
python3 -B scripts/release_version.py prepare <new-version> --pr
```

Merge that PR after its required checks pass. To ship an Alpha, Beta, RC or
pre-v1 release, run Stage acceptance on `main` with publication enabled:

```sh
gh workflow run stage-acceptance.yml --ref main -f milestone=m6 -f publish=true
```

One run builds and tests the candidate. The release workflow verifies
and signs those exact packages, creates `v<version>` on the accepted
commit, checks the uploaded assets, then publishes the GitHub Release.
A regular merge, or an M6 run without `publish=true`, does not ship.
Withdrawn versions are blocked from reuse. Stable v1 and later follow
the signed hardware procedure below.

## Publish to package registries

| Destination | Switch for automatic publication after GitHub | Required setup |
| --- | --- | --- |
| Docker Hub | `DOCKERHUB_PUBLISH=true` | `DOCKERHUB_NAMESPACE`, `DOCKERHUB_USERNAME`, `DOCKERHUB_TOKEN` |
| PyPI | `PYPI_PUBLISH=true` | Trusted publishing for `mark0-cn/GoldenHoop`, `publish-python.yml`, environment `pypi` |
| crates.io | `CRATES_IO_PUBLISH=true` | `CARGO_REGISTRY_TOKEN` scoped to the four SDK crates; first publication needs permission to create them |

Set only the repository variables for the registries you intend to use.
Each publisher checks the tag, signed release manifest and exact artifact
before uploading. Outcomes appear in their own jobs or workflow runs.
To retry a registry without running M6 again:

```sh
gh workflow run publish-agent-dockerhub.yml --ref main -f tag=<tag>
gh workflow run publish-python.yml --ref main -f tag=<tag>
gh workflow run publish-rust.yml --ref main -f tag=<tag>
```

## What the M6 release gate verifies

The host job exports and reloads the tested agent image, builds the SDK
packages, and runs both earlier and candidate SDKs against the staged host
binaries. It installs the earlier wheel and crates from the verified
release when available. For withdrawn versions, it uses exact mapped source
revisions from the [catalog](../../packaging/releases.json).
The workflow verifies the package checksums and requires complete cleanup.

Distribution includes the Linux bundles, Docker image archive, Python wheel,
four Cargo packages, SPDX inventories and a signed release manifest.
Use `gh attestation verify FILE --repo mark0-cn/GoldenHoop` to verify an asset.

The release candidate must satisfy the [project design](../design.md) and
the [milestone requirements](../roadmap.md), including the
[retained M5 cluster coverage](verification.md#retained-acceptance-by-milestone)
on the exact candidate revision.
Run the retained stage only for acceptance; use the affected fixture
while developing individual features.

Run the combined runtime and package acceptance on the candidate branch:

```sh
gh workflow run stage-acceptance.yml --ref <candidate-branch> -f milestone=m6
```

Require the `m6-stage-report` from the same run and attempt, with
`result: passed`, the exact candidate `source_commit`, both archive
digests and no failures. The retained M4 and M5 verifiers download only
their own reports. The fresh single-host install, benchmark and populated
upgrade share one host archive. The separately built Kubernetes and native
archive feeds the four Kubernetes workload jobs and both installed native KVM
jobs independently; those jobs do not wait for each other. The final
verifier rehashes both archives, their individual members and the source
inputs. If a candidate changes or an attempt has mixed evidence, start a
fresh stage run for the candidate. A successful individual job is not a
combined result.

While developing an installation or expiry fix for either Firecracker
path, use the focused packaged check. It builds one exact archive and
runs only the native supervisor upgrade and Kubernetes Firecracker gates.
Push a candidate under `codex/m6-firecracker-*` to trigger it, or dispatch
it after the workflow is present on the default branch:

```sh
gh workflow run focused-checks.yml --ref <candidate-branch> -f area=firecracker-install -f case=packaged
```

The focused run deliberately emits no combined stage report. A repaired
candidate still needs the full M6 stage before it can be merged and
released.

Use the report's version, revision and exact archive digests in the
release notes and asset manifest. Publish the two tested archive files and
their checksum files, not a rebuild for the tag. Check the capability
matrix and notes against the passing receipts before publishing. This
follows [OpenSandbox's release design](https://github.com/opensandbox-group/OpenSandbox/blob/main/oseps/0016-unified-umbrella-release-governance.md)
of one release identity and an artifact manifest shared by the validation
and publication steps.


Once the accepted commit is on `main`, prepare immutable release inputs
with the read-only workflow job. To publish, select `publish=true` on
the release dispatch; it repeats verification before using a token with
write access. Refuse a mismatched version, revision, attempt, missing
artifact or previous release with different contents.

```sh
gh workflow run release-linux.yml --ref main -f stage_run=<passing-m6-run>
gh workflow run release-linux.yml --ref main -f stage_run=<passing-m6-run> -f publish=true
```

The workflow binds the two tested archives, the stage report and the raw
benchmark to the version in `Cargo.toml` and to the notes in
`docs/releases/<version>.md`. The published tag points to the accepted
source. The workflow checks server-reported size and SHA-256 for every
asset on the draft before it can publish; it reads those facts back after
publication. A matching incomplete draft can receive missing assets on a
repeat run. A mismatched tag or attachment is not overwritten.

To verify a release after downloading its assets:

```sh
sha256sum --strict --check SHA256SUMS
git rev-parse v<version>^{commit}
```

Match that commit against `GOLDENHOOP-RELEASE.json` and the
`source_commit` field of `m6-stage-report.json`. Review the run referenced
by the manifest, the installation scope and the benchmark before making
a support or performance claim.

Merging the M6 source to `main` does not attest to NVIDIA hardware acceptance.
Stable v1 and later also require the [signed NVIDIA lab evidence](../kubernetes-gpu.md#signed-evidence-for-release)
for the same candidate archive and the same M6 run and attempt. Pass the
packed receipt as `nvidia_evidence` to the Linux release workflow. The
verifier checks the lab signature, both hardware reports and the exact
packaged operator's live admission receipt. It also checks their source
fingerprints, running binary hashes, and original device and collection
identities. The publish job rechecks the signature and the
sealed payload before making a release public. The verified report and
signature become checksummed release assets. Pre-v1 and prerelease
payloads retain their original asset set.

| Required outcome | Evidence for acceptance |
| --- | --- |
| Repeatable single-host installation | Install verified release artifacts into a fresh supported Linux host. Start the control service, worker and configured runtime. Authenticate the first request, run a command, retain a file and collect the original sandbox after restart. Verify unsupported profiles stay unavailable. |
| Repeatable Kubernetes installation | Install the bindings, admission, operator and scoped worker identities on a real cluster with PostgreSQL and S3. Verify gVisor, Kata and Firecracker according to their profile-specific prerequisites and documented capabilities. |
| Durable private volume namespace | Boot a real volume-bearing VM using the installed service. Kill the original manager, recover the original VM, namespace and mount identities, and continue original guest I/O. Positively verify all original VM, alias mount and attachment lease collection before releasing the namespace. Exercise a failed retirement without releasing the descriptor. |
| Versioned upgrade and recovery | Upgrade a populated supported install using documented compatible versions. Preserve configuration/metadata identities, retained artifacts and volume bytes; verify delayed requests are fenced and the recovery procedure works when a migration is interrupted. Record which upgrades require a drain and which rollback combinations are supported. |
| Reproducible benchmarks | Publish commands, machine/kernel/runtime versions, workload, cache state, concurrency and sample sizes. Measure create acknowledgement separately from verified agent readiness, command completion and confirmed deletion. Include failures, cleanup and resource usage in the result. |
| Capability and platform matrix | Review the [runtime capability matrix](../runtime-capabilities.md) against the passing candidate receipts. Keep tested configuration, opt-in probes, unsupported profiles and skipped or unverified runs distinct. |
| Release provenance | Publish versioned artifacts, their digests, source revision, release notes and the successful gate report. Verify clean installation and the documented upgrade against those exact artifacts. |

The [single-host installation](../single-host-installation.md) documents the
SQLite and gVisor package. The `single-host-install` workflow checks an
installed copy of the checksummed candidate archive. An API-only smoke
result does not satisfy the workload or upgrade requirements.
The [installed gVisor benchmark](../lifecycle-benchmark.md) records the
separate create, readiness, command and collection timings on that copy.
The [Kubernetes installation guide](../kubernetes-installation.md) gives
the order for applying verified, scoped components from a candidate
archive. The package workflow verifies the administrative foundation.
It also installs the same archive on four fresh clusters with PostgreSQL
and S3: gVisor lifecycle, gVisor CSI, Kata QEMU and native Firecracker.
Require a same-run package digest, all four workload receipts, the
administrative receipt, original resource collection and independently
confirmed fixture cleanup. Each report binds the installed programs,
manifest generation and applied schemas to the tested archive. The
two VM reports additionally bind guest programs and require actual
hardware use.
The [offline upgrade preparation](../single-host-upgrade.md) checks the
SQLite copy and original identity before a live upgrade. It is separate
from the installed upgrade and actual data preservation gate. The
`single-host-version-upgrade` workflow exercises the populated SQLite and
gVisor package with a pinned earlier binary and a bounded rollback before
new API admissions. Native backing bytes and release-version provenance
require their own observations.

The [Firecracker installation service](../firecracker-installation.md)
provides the mount namespace ownership and explicit retirement path. Its
independent fixture exercises the real systemd descriptor store and a
private kernel mount. The release gate still requires the same lifecycle
with a real volume-bearing KVM VM and original native leases.
Run that hardware case separately while developing the installation:

```sh
gh workflow run focused-checks.yml --ref <candidate-branch> -f area=firecracker-install -f case=volumes
```

Require the `firecracker-installed-native-volumes` receipt with the
candidate's source hashes, original namespace and mount IDs after
manager recovery, continued guest I/O, closed original mount leases,
actual descriptor removal and complete fixture collection.

For the [stopped supervisor upgrade](../firecracker-installation.md#upgrade-the-installed-supervisor):

```sh
gh workflow run focused-checks.yml --ref <candidate-branch> -f area=firecracker-install -f case=upgrade
```

Require `firecracker-installed-supervisor-upgrade` on the candidate branch.
It builds the earlier and candidate supervisor from their exact revisions.
The M6 combined run uses the packaged candidate supervisor, other installed
programs, unit template and guest assets for both installed KVM cases.
The previous supervisor must boot a KVM guest, write and flush the original
volume, collect its VM and drain. Confirm the replacement admits work only
under the original namespace, with a new epoch, the same backing file and
store identity, and the original bytes visible to a fresh read-only KVM
guest. Require refusal of a delayed request for the collected sandbox,
the original writer's collected journal unchanged and readable, actual
cleanup of both generations and original descriptor retirement.
Before activation, cancel a prepared replacement and verify that the
original manager can resume with the same namespace, volume store and
backing bytes. The separate systemd fixture exercises an interrupted
configuration publication. This gate covers a supervisor change within a
stable native volume format, not a guest snapshot or host migration.
