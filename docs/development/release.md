# Release GoldenHoop

## Start a release

In GitHub, open [Actions → Release](https://github.com/mark0-cn/GoldenHoop/actions/workflows/release-linux.yml),
select **Run workflow** on `main`, and enter `version`. For example,
`0.1.0-alpha.3` creates the tag `v0.1.0-alpha.3` after acceptance passes.

- Use `X.Y.Z` or `X.Y.Z-alpha.N`, `X.Y.Z-beta.N`, `X.Y.Z-rc.N`.
- Use decimal digits, no leading zeros, and a prerelease number of at least 1.
  Do not include a `v` prefix, whitespace, or build metadata such as `+build.1`.
- Pick a version greater than the current workspace version and all published
  or withdrawn versions. Existing tags are refused.
- Select **Check the request without releasing** to validate the version and
  metadata without starting acceptance or creating a branch, tag or release.

CI synchronizes Cargo and its lockfile, the Python SDK, the OpenAPI
version, and release notes in a candidate commit derived from `main`.
Follow the Acceptance link in the request summary. A passing run promotes the
exact tested commit to a tag and a GitHub Release, then dispatches any enabled
registry publishers. No version bump PR is needed. A regular merge or a
standalone Acceptance run does not publish.

Changes merged after the request stay out of that release. Fix failed
acceptance before starting a new Release request. If a run fails while uploading a draft,
retry the failed promotion job in the original run; it will only resume a
matching tag and draft. Stable versions from `1.0.0` on also require
[signed NVIDIA hardware evidence](../kubernetes-gpu.md#signed-evidence-for-release).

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

## What release acceptance verifies

The host job exports and reloads the tested agent image, builds the SDK
packages, and runs both earlier and candidate SDKs against the staged host
binaries. It installs the earlier wheel and crates from the verified
release when available. For withdrawn versions, it uses exact mapped source
revisions from the [catalog](../../packaging/releases.json).
The workflow verifies the package checksums and requires complete cleanup.

Distribution includes the Linux bundles, Docker image archive, Python wheel,
four Cargo packages, SPDX inventories and a signed release manifest.
Verify the manifest and check the downloaded files against its digests:

```sh
approval=$(jq -r .approval_commit GOLDENHOOP-RELEASE.json)
gh attestation verify GOLDENHOOP-RELEASE.json --repo mark0-cn/GoldenHoop \
  --signer-workflow mark0-cn/GoldenHoop/.github/workflows/release-linux.yml \
  --signer-digest "$approval" --source-ref refs/heads/main --source-digest "$approval"
jq -r '.files | to_entries[] | "\(.value.sha256)  \(.key)"' GOLDENHOOP-RELEASE.json |
  sha256sum --strict --check -
```

To verify a bundle, wheel, crate or SPDX inventory directly, pass its file
to `gh attestation verify` with
`--predicate-type https://github.com/mark0-cn/GoldenHoop/attestations/release-acceptance/v1`
and the same signer and approval checks. The manifest names the tested build
commit separately from the protected commit that signed its verification.

The release candidate must satisfy the [project design](../design.md) and
the [release gates](../roadmap.md#v10-gates), including the
[retained cluster coverage](verification.md#retained-acceptance-by-milestone)
on the exact candidate revision.
Run the retained stage only for acceptance; use the affected fixture
while developing individual features.

To verify packages on a branch without promoting a release, select the
`release` suite in **Acceptance**:

```sh
gh workflow run stage-acceptance.yml --ref <candidate-branch> -f suite=release
```

Require the `release-acceptance-report` from the same run and attempt, with
`result: passed`, the exact candidate `source_commit`, both archive
digests and no failures. The runtime and cluster verifiers download only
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
candidate still needs the full release acceptance before it can ship.

Use the report's version, revision and exact archive digests in the
release notes and asset manifest. Publish the two tested archive files and
their checksum files, not a rebuild for the tag. Check the capability
matrix and notes against the passing receipts before publishing. This
follows [OpenSandbox's release design](https://github.com/opensandbox-group/OpenSandbox/blob/main/oseps/0016-unified-umbrella-release-governance.md)
of one release identity and an artifact manifest shared by the validation
and publication steps.


The tag points to the tested version commit, one commit above its
`main` base. Match `git rev-parse v<version>^{commit}` to `source_commit`
in both `GOLDENHOOP-RELEASE.json` and `release-acceptance-report.json`.
The manifest also links to the exact Acceptance run and attempt. The
publication job reads back the digest and size of every asset before
making the draft public and checks them again afterward.

Merging GPU support does not attest to hardware acceptance. A stable
release starting at `1.0.0` waits after the automated checks. Use the
same tested Kubernetes archive and attempt to collect the
[signed NVIDIA report](../kubernetes-gpu.md#signed-evidence-for-release).
Submit it to **Release** with the same version and Acceptance run ID.
The verifier checks the lab signature, the hardware reports and the
operator's live admission receipt. The signed evidence becomes part of
the checksummed release.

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
Release acceptance uses the packaged candidate supervisor, other installed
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
