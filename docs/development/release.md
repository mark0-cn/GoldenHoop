# Release GoldenHoop

## Choose a version

GoldenHoop uses `MAJOR.MINOR.PATCH` for its release number. Under
[Semantic Versioning](https://semver.org/), major versions can break public API
compatibility, minor versions add compatible features, and patch versions make
compatible fixes. The public API may still change during `0.x` development.

| Version input | Example Git tag | When to choose it |
| --- | --- | --- |
| `X.Y.Z-alpha.N` | `v0.1.0-alpha.3` | Give early users something to try while features and interfaces are still changing. |
| `X.Y.Z-beta.N` | `v0.1.0-beta.1` | Invite broader testing of features and compatibility. |
| `X.Y.Z-rc.N` | `v0.1.0-rc.1` | Test a candidate that could become the final release if no issue blocks it. |
| `X.Y.Z` | `v0.1.0` | Publish without a prerelease suffix. From `1.0.0` onward this requires signed NVIDIA hardware evidence. |

For the same `X.Y.Z`, the order is alpha, beta, rc, then the version without
a suffix. The three suffixes all produce GitHub prereleases; you can skip
stages. Use decimal digits, no leading zeros, and `N` of at least 1. The input
does not include `v`, whitespace, or build metadata such as `+build.1`.
Pick a version higher than the workspace version and every published or
withdrawn version. Existing tags are refused.

For example, `0.1.0-alpha.3` is the Rust package version, `0.1.0a3` is the
corresponding Python package version, and `v0.1.0-alpha.3` is the Git tag.
See [Tags](https://github.com/mark0-cn/GoldenHoop/tags) for tagged commits and
[Releases](https://github.com/mark0-cn/GoldenHoop/releases) for public downloads.

## Start a release

In GitHub, open [Actions → Release](https://github.com/mark0-cn/GoldenHoop/actions/workflows/release-linux.yml),
select **Run workflow** on `main`, and enter `version` without the `v` prefix.
Leave the Acceptance run ID and NVIDIA evidence empty for the initial request.
Select **Check the request without releasing** to validate the version and
metadata without starting Acceptance or creating a branch, tag or release.

CI synchronizes Cargo and its lockfile, the Python SDK, and the OpenAPI
version in a candidate commit derived from `main`. It generates release
notes for the requested version in that commit.
Follow the Acceptance link in the request summary. After all required checks
pass, **Release** tags the tested commit, publishes the GitHub Release, and
starts any enabled registry publishers. A PR merge, a manual tag push, or a
standalone Acceptance run does not start publication. Changes merged after the
request stay out of that release.

## Publish to package registries

| Destination | Switch for automatic publication after GitHub | Required setup |
| --- | --- | --- |
| Docker Hub | `DOCKERHUB_PUBLISH=true` | `DOCKERHUB_NAMESPACE`, `DOCKERHUB_USERNAME`, `DOCKERHUB_TOKEN` |
| PyPI | `PYPI_PUBLISH=true` | Trusted publishing for `mark0-cn/GoldenHoop`, `publish-python.yml`, environment `pypi` |
| crates.io | `CRATES_IO_PUBLISH=true` | `CARGO_REGISTRY_TOKEN` scoped to the four SDK crates; first publication needs permission to create them |

Set only the repository variables for the registries you intend to use.
Each publisher checks the tag, signed release manifest and exact artifact
before uploading. Docker Hub and crates.io appear as separate jobs in
**Release**. After GitHub publishes the release, **Start PyPI trusted publishing**
dispatches **Publish the accepted Python SDK** on `main`.

## Retry a failed release

| Where it stopped | What to do |
| --- | --- |
| Release Acceptance failed | Fix the failure and start a new **Release** request on `main` after the failed candidate is collected. Reuse the version only if it is still eligible and has no tag. |
| GitHub promotion or upload failed | If the tag already points to the tested candidate, rerun the failed job in the original **Release** promotion run. Any existing draft must match that candidate. If the tag was never created and the candidate was collected, start a new request after fixing the cause. |
| Docker Hub, PyPI, or crates.io failed after GitHub published the release | Rerun the failed registry job in **Release** or, for a failed PyPI upload, the job in **Publish the accepted Python SDK**. The registry retry uses the already published tag and does not repeat Acceptance. |

Use GitHub's [job rerun controls](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs)
to retry the original revision. Keep the tag and the tested artifacts tied to
the same candidate.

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
PRs that change the installation or upgrade paths automatically run the
affected cases. Changes to the CI test catalog or shared recipes also
run a full package audit with publishing disabled.

Require the `release-acceptance-report` from the same run and attempt,
with `result: passed`, the exact candidate `source_commit`, both archive
digests and no failures. The fresh single-host install, benchmark and
populated upgrade share one host archive. The Kubernetes and native
installation cases use a separate archive built once in the same run.
The verifier rehashes both archives, their members and the source inputs.
An individual passing job is insufficient evidence for release.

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
Submit the packed inputs from that guide to **Release** on `main`: the same
`version` and `stage_run` and the signed evidence in `nvidia_evidence`.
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
SQLite and gVisor package. The single-host installation case checks an
installed copy of the checksummed candidate archive. An API-only smoke
result does not satisfy the workload or upgrade requirements.
The [installed gVisor benchmark](../lifecycle-benchmark.md) records the
separate create, readiness, command and collection timings on that copy.
The [Kubernetes installation guide](../kubernetes-installation.md) gives
the order for applying verified, scoped components from a candidate
archive. The package checks verify the administrative foundation.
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
`single-host-version-upgrade` receipt records a check of the populated SQLite and
gVisor package with a pinned earlier binary and a bounded rollback before
new API admissions. Native backing bytes and release-version provenance
require their own observations.

The [Firecracker installation service](../firecracker-installation.md)
provides the mount namespace ownership and explicit retirement path. Its
independent fixture exercises the real systemd descriptor store and a
private kernel mount. The release gate still requires the same lifecycle
with a real volume-bearing KVM VM and original native leases.
A PR changing the native service or its installed volume path runs the affected hardware case automatically.

Require the `firecracker-installed-native-volumes` receipt with the
candidate's source hashes, original namespace and mount IDs after
manager recovery, continued guest I/O, closed original mount leases,
actual descriptor removal and complete fixture collection.

For the [stopped supervisor upgrade](../firecracker-installation.md#upgrade-the-installed-supervisor):, check the native upgrade job on the PR.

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
