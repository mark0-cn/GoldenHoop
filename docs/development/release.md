# Release GoldenHoop

[简体中文](release.zh-CN.md)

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

Open [Actions → Release](https://github.com/mark0-cn/GoldenHoop/actions/workflows/release-linux.yml)
and choose **Run workflow** on `main`. For a normal release, enter the version
once, without `v`. Leave `stage_run` and `nvidia_evidence` empty and leave
`validate_only` unchecked.

1. **Release prepares a candidate.** It commits the synchronized Cargo,
   Python, TypeScript and OpenAPI versions and release notes on a candidate branch, then
   starts the candidate run titled **Acceptance: release**. Follow the link
   in the run summary. A green request means the candidate was submitted,
   not published.
2. **The candidate hands the result back to `main`.** Its Release workflow
   calls the reusable **Acceptance** checks for that exact commit. A separate
   job then dispatches **Release** on `main` with the version and candidate
   run ID. Ordinary PR checks and scheduled audits do not have a publication
   step. Changes merged after the request stay out of the candidate.
3. **Release verifies and publishes.** It checks the original request, candidate
   commit and artifacts from the successful Acceptance attempt, then tags that
   commit, publishes the GitHub Release and starts the enabled registry
   publishers. Look for the version on the [Releases page](https://github.com/mark0-cn/GoldenHoop/releases)
   to confirm GitHub publication; each registry reports its own result.
   Stable versions from `1.0.0` onward also require the
   [signed NVIDIA hardware report](../kubernetes-gpu.md#signed-evidence-for-release).

The published tag supplies the default English and Chinese documentation.
The site verifies its release manifest, builds the tagged guides with their
matching SDK versions, and offers the current main branch at `/GoldenHoop/dev/`.
The release notes link to the installer, checksums and runtime matrix for that tag.

## Resume or rehearse without starting another Acceptance

If Acceptance passed but publication did not start, open the candidate's
**Acceptance: release** run. In its URL, `…/actions/runs/<run-id>`, copy the
numeric **run ID** (not a job ID, attempt number or the original Release run
ID). Open **Release** on `main` and use the same version and this ID. The
workflow must still be able to verify the original candidate and obtain the
artifacts from the accepted attempt. A failed Acceptance run cannot be resumed
as a successful one.

| What you want to do | Inputs to Release on `main` |
| --- | --- |
| Check a proposed version before creating a candidate | Enter `version`, leave `stage_run` empty and check **Check the request without releasing** (`validate_only`). This checks the version and planned metadata; it does not start Acceptance. |
| Rehearse promotion of an already accepted candidate | Enter the matching `version` and `stage_run` and check `validate_only`. This verifies the existing run and its evidence without tagging, publishing, or consuming the candidate. |
| Publish that accepted candidate | Use the same `version` and `stage_run` with `validate_only` unchecked. Release uses the accepted artifacts without rebuilding them or running Acceptance again. |

For prereleases and stable `0.x`, leave `nvidia_evidence` empty. For stable
`1.0.0` and later, collect and supply signed NVIDIA evidence from the **same
candidate, Kubernetes archive and Acceptance attempt** before rehearsing or
publishing the promotion. A successful automated run alone does not meet
this hardware gate.

## Publish to package registries

| Destination | Switch for automatic publication after GitHub | Required setup |
| --- | --- | --- |
| Docker Hub | `DOCKERHUB_PUBLISH=true` | `DOCKERHUB_NAMESPACE`, `DOCKERHUB_USERNAME`, `DOCKERHUB_TOKEN` |
| PyPI | `PYPI_PUBLISH=true` | Trusted publishing for `mark0-cn/GoldenHoop`, `publish-python.yml`, environment `pypi` |
| crates.io | `CRATES_IO_PUBLISH=true` | `CARGO_REGISTRY_TOKEN` scoped to the four SDK crates. First publication needs permission to create them. |
| npm | `NPM_PUBLISH=true` | Configure the [trusted publisher](https://docs.npmjs.com/trusted-publishers/) for `@goldenhoop/client` with this repository, workflow `release-linux.yml`, GitHub environment `npm` and permission to publish. |

Set only the repository variables for the registries you intend to use.
Each publisher checks the tag, signed release manifest and exact artifact
before uploading. Docker Hub and crates.io appear as separate jobs in
**Release**. After GitHub publishes the release, **Start PyPI trusted publishing**
dispatches **Publish the accepted Python SDK** on `main`.

The npm job downloads the signed release tarball, checks its name and version,
and publishes the verified bytes using OIDC. It uses `next` for prereleases
and `latest` for stable versions. It then compares the public registry's SHA-512
integrity with that exact tarball. A matching existing version is safe to retry.
A conflicting version fails the job. Rerun the failed npm job after fixing
publisher configuration.

For releases that ship `goldenhoop-docker.sh` and `goldenhoop-compose.yaml`, Docker Hub has two tags in
the same repository: `server-vX.Y.Z` contains the host programs and `vX.Y.Z`
is the sandbox agent (both include any prerelease suffix). Point users to the
[Compose instructions](../quickstart.md#docker-compose) for the server. The
older v0.1.0-beta.1 agent tag keeps its original meaning. The release also
attaches the server image archive and its SPDX inventory alongside the native
package. The server is built from that exact package, and Acceptance loads the
saved image before testing it. A registry retry verifies existing tags and
uploads only missing ones; a conflicting tag stops publication.

## Retry a failed release

| Where it stopped | What to do |
| --- | --- |
| Release Acceptance failed | Fix the failure and start a new **Release** request on `main` after the failed candidate is collected. Reuse the version only if it is still eligible and has no tag. |
| The handoff is missing after Acceptance passed | Resume with the matching version and Acceptance run ID as described above. Check whether promotion is already running before starting another one. |
| Verification, tagging or GitHub upload failed after Acceptance passed | The accepted candidate is kept for recovery. Fix the cause and rerun the failed promotion job, or resume with the same `version` and `stage_run` if promotion never started. If the tag or a draft already exists, it must match the tested candidate. Do not move the tag. |
| Docker Hub or crates.io failed after GitHub published the release | Rerun only the failed registry job in the original **Release** promotion run. It uses the already published tag. |
| PyPI failed after GitHub published the release | If dispatch failed, rerun **Start PyPI trusted publishing** in **Release**. If the Python workflow started but upload failed, rerun its failed job in **Publish the accepted Python SDK**. Neither path repeats Acceptance. |

Use GitHub's [job rerun controls](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/re-run-workflows-and-jobs)
to retry the original revision. Keep the tag and the tested artifacts tied to
the same candidate.

## What release acceptance verifies

The host job exports and reloads the agent and server images, builds the SDK
packages, and runs both earlier and candidate SDKs against the staged host
binaries. It installs the earlier wheel and crates from the verified
release when available. For withdrawn versions, it uses exact mapped source
revisions from the [catalog](../../packaging/releases.json).
It also starts the reloaded server with the shipped Compose file, checks
API authentication, executes a sandbox task and verifies cleanup. The
server image is built from the accepted host archive without recompilation.

Distribution includes the Linux bundles, both Docker image archives, the
launcher and Compose file, SDK packages, SPDX inventories and a signed release manifest.
Format 6 also ships the single-file Linux wizard `goldenhoop-install-linux-amd64`,
the TypeScript SDK `goldenhoop-client-VERSION.tgz` and the Helm chart
`goldenhoop-VERSION.tgz`. The wizard contains the exact tested shell installer.
The chart and application versions match the release. Generated notes include the
first-parent change log and a link to the complete comparison.

| SDK | Candidate service | Previous client against candidate |
| --- | --- | --- |
| Python | Install the wheel in a clean venv and execute a sandbox task | Previous verified wheel or retained source |
| Rust | Install four packaged crates and execute a sandbox task | Previous verified crates or retained source |
| TypeScript | Install the tarball offline on Node 22 and verify files, SSE, replay, cancellation and cleanup | Previous verified tarball when that release shipped one |

The signed report records the clients exercised and the original baseline commit.
Four online and seven disconnected VM receipts must pass before the final report is
uploaded. The verifier checks the run, attempt, workload and cleanup against each
artifact. The online K3s case binds the deployed chart digest and the results of the
failover and rollback drill. The manifest carries all eleven receipt identities. Both online cluster jobs verify storage installation with Docker Hub unavailable. Ubuntu 22.04 also reproduces and resumes the interrupted beta.4 deployment.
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

For a stable release from `1.0.0` onward, the verifier also checks the lab
signature, hardware reports and operator's live admission receipt. The
[NVIDIA hardware guide](../kubernetes-gpu.md#signed-evidence-for-release)
shows how to pack the signed report and rehearse the continuation before
publishing. The verified evidence becomes part of the checksummed release.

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
