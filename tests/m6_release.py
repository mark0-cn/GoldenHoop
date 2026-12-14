"""Verify release acceptance and publish its exact Linux payload."""
import argparse
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import zipfile

from m4_stage_report import GIT_SHA, SHA256, file_sha, git_hashes, require
from m5_stage_report import RECEIPTS as M5_RECEIPTS, loaded
from m6_stage_report import HOST, JOBS, KUBE, REPORTS, disk_sha, package_specs, read_archive, verify_host
from nvidia_stage_report import REPORT as NVIDIA_REPORT, SIGNATURE as NVIDIA_SIGNATURE, needs_nvidia
from nvidia_stage_report import unpack_evidence, verify_signature, verify_report as verify_nvidia_report
from release_distribution import ARTIFACT as DISTRIBUTION, RECEIPT as DISTRIBUTION_RECEIPT
from release_distribution import distribution_format, files as distribution_files, read_receipt as read_distribution
import release_installer as installer
import installer_dependency_release as offline_deps


STAGE = ".github/workflows/stage-acceptance.yml"
RELEASE = ".github/workflows/release-linux.yml"
PACKAGE_NAMES = (HOST, KUBE)
STAGE_ARTIFACT = "release-acceptance-report"
STAGE_REPORT = STAGE_ARTIFACT + ".json"
STAGE_ZIP = STAGE_ARTIFACT + ".zip"
BENCHMARK = "single-host-benchmark.json"
NOTES = "RELEASE-NOTES.md"
MANIFEST = "GOLDENHOOP-RELEASE.json"
SUMS = "SHA256SUMS"
ACKNOWLEDGED = {STAGE_ARTIFACT, "single-host-benchmark", *(name + "-candidate" for name in PACKAGE_NAMES)}
DOWNLOADED = ACKNOWLEDGED - {STAGE_ARTIFACT}
ARCHIVE_ASSETS = {name + ".tar.gz" + suffix for name in PACKAGE_NAMES for suffix in ("", ".sha256")}
CONTENT_NAMES = {STAGE_REPORT, BENCHMARK, NOTES, *ARCHIVE_ASSETS}
SEAL_NAMES = CONTENT_NAMES | {MANIFEST, SUMS}
VERSION = re.compile(r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}(?:-(?:alpha|beta|rc)\.[1-9][0-9]*)?")
REPO = re.compile(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+")
RUN_ID = re.compile(r"[1-9][0-9]{0,19}")
MAX_REPORT_ZIP = 2 * 1024**2


def valid_digest(value):
    return isinstance(value, str) and SHA256.fullmatch(value) is not None


def identity(repo, revision, run_id):
    require(REPO.fullmatch(repo) and GIT_SHA.fullmatch(revision) and RUN_ID.fullmatch(run_id),
            "invalid repository, source revision or stage run")


def stage_identity(run, repository, revision, run_id, branch=None):
    identity(repository, revision, run_id)
    require(str(run["id"]) == run_id and (run["path"] == STAGE or (branch and run["path"] == RELEASE))
            and run["repository"]["full_name"] == repository == run["head_repository"]["full_name"]
            and run["event"] == "workflow_dispatch" and run["head_sha"] == revision
            and run["status"] == "completed" and run["conclusion"] == "success",
            "expected a successful Acceptance run for this exact repository and revision")
    if branch:
        require(run["head_branch"] == branch and run["display_title"] == "Acceptance: release"
                and run["actor"]["login"] == "github-actions[bot]", "acceptance does not belong to this release candidate")
    attempt = run["run_attempt"]
    require(type(attempt) is int and attempt > 0, "missing exact stage attempt")
    return attempt


def stage_artifacts(items, run, revision, distribution=False, installers=False):
    result = {}
    required = ACKNOWLEDGED | ({DISTRIBUTION} if distribution else set()) | ({installer.ARTIFACT} if installers else set())
    for item in items:
        name = item["name"]
        if name not in required:
            continue
        binding = item["workflow_run"]
        digest = item["digest"]
        identifier = item["id"]
        require(name not in result and item["expired"] is False
                and type(identifier) is int and identifier > 0
                and isinstance(digest, str) and digest.startswith("sha256:") and valid_digest(digest[7:])
                and binding["id"] == run["id"] and binding["head_sha"] == revision
                and binding["repository_id"] == binding["head_repository_id"] == run["repository"]["id"],
                f"invalid artifact identity for {name}")
        if name == STAGE_ARTIFACT:
            require(0 < item["size_in_bytes"] <= MAX_REPORT_ZIP, "stage report artifact exceeds its limit")
        result[name] = {"id": identifier, "sha256": digest[7:]}
    require(set(result) == required and len({item["id"] for item in result.values()}) == len(result),
            "stage artifacts missing or duplicated")
    return result


def report_from_zip(blob, expected_digest):
    require(0 < len(blob) <= MAX_REPORT_ZIP and file_sha(blob) == expected_digest,
            "stage report artifact digest differs")
    with zipfile.ZipFile(io.BytesIO(blob)) as archive:
        require(archive.namelist() == [STAGE_REPORT], "wrong stage report artifact contents")
        info = archive.getinfo(STAGE_REPORT)
        require(0 < info.file_size <= 4 * 1024**2, "stage report exceeds its limit")
        return archive.read(info)


def verify_stage_report(receipt, revision, run_id, attempt, version):
    require(receipt["source_commit"] == revision and receipt["run_id"] == run_id
            and receipt["run_attempt"] == str(attempt) and receipt["release_version"] == version
            and receipt["result"] == "passed" and receipt["failures"] == []
            and receipt["jobs"] == dict.fromkeys(JOBS, "success"),
            "acceptance report did not pass for this version, source, run and attempt")
    reports = receipt["reports"]
    require(reports.keys() == REPORTS.keys() and all(valid_digest(proof["sha256"]) for proof in reports.values())
            and reports["retained"]["verified_kubernetes_receipts"] == len(M5_RECEIPTS)
            and all(type(proof.get("verified_source_inputs")) is int and proof["verified_source_inputs"] > 0
                    for name, proof in reports.items() if name != "retained"),
            "acceptance report omits a required runtime result")
    require(set(receipt["archives"]) == set(PACKAGE_NAMES), "acceptance report omits a required tested archive")


def checkout_metadata(root, revision):
    require(subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True, timeout=15).strip() == revision,
            "release checkout differs from the accepted revision")
    data = subprocess.check_output(["git", "show", f"{revision}:Cargo.toml"], cwd=root, timeout=15)
    return tomllib.loads(data.decode())["workspace"]


def checkout_version(root, revision):
    version = checkout_metadata(root, revision)["package"]["version"]
    require(VERSION.fullmatch(version), "unsupported release version")
    return version


def write(path, body):
    with path.open("xb") as file:
        file.write(body)


def write_json(path, data):
    write(path, (json.dumps(data, indent=2, sort_keys=True) + "\n").encode())


def digest_files(root, names):
    digests = {}
    for name in sorted(names):
        file = root / name
        large = name in offline_deps.STORAGE_ASSETS.values() or name.startswith((
            "goldenhoop-desktop-linux-amd64-", "goldenhoop-offline-linux-amd64-", "goldenhoop-deps-ubuntu-"))
        require(file.is_file() and not file.is_symlink() and 0 < file.stat().st_size <= (installer.MAX if large else 512 * 1024**2),
                f"invalid release file {name}")
        digests[name] = {"sha256": disk_sha(file), "bytes": file.stat().st_size}
    return digests


def checksum_text(entries):
    return "".join(f'{item["sha256"]}  {name}\n' for name, item in sorted(entries.items())).encode()


def required_assets(version, schema=1):
    content = CONTENT_NAMES | ({NVIDIA_REPORT, NVIDIA_SIGNATURE} if needs_nvidia(version) else set())
    if schema >= 2:
        content |= distribution_files(version, schema) | {DISTRIBUTION_RECEIPT}
    if schema >= 4:
        content |= {installer.INSTALL, *installer.names(version)}
    if schema >= 5:
        content |= offline_deps.pack_assets(version, schema)
    if schema >= 6:
        content.add(installer.NATIVE_ENTRY)
    if schema >= 7:
        content.update(offline_deps.STORAGE_ASSETS.values())
    return content, content | {MANIFEST, SUMS}


def prepare(repo, incoming, index, output, nvidia_packet="", nvidia_key=None):
    repository, revision = index["repository"], index["source_commit"]
    run_id, attempt = index["stage_run_id"], index["stage_run_attempt"]
    identity(repository, revision, run_id)
    version = checkout_version(repo, revision)
    schema = distribution_format(checkout_metadata(repo, revision))
    distro = schema >= 2
    extra = {offline_deps.pack_artifact(ubuntu, mode) for ubuntu, mode in offline_deps.variants(schema)} if schema >= 5 else set()
    require(bool(nvidia_packet) == needs_nvidia(version),
            "stable v1 and later require signed physical NVIDIA evidence")
    require(type(attempt) is int and attempt > 0, "invalid stage attempt")
    require(set(index["artifacts"]) == ACKNOWLEDGED | ({DISTRIBUTION} if distro else set()) |
            ({installer.ARTIFACT} if schema >= 4 else set()) | extra
            and all(type(row["id"]) is int and row["id"] > 0 and valid_digest(row["sha256"])
                    for row in index["artifacts"].values()), "invalid verified run index")
    report_zip = incoming / STAGE_ZIP
    require(report_zip.is_file() and not report_zip.is_symlink() and report_zip.stat().st_size <= MAX_REPORT_ZIP,
            "invalid stage report download")
    report_raw = report_from_zip(report_zip.read_bytes(),
                                index["artifacts"][STAGE_ARTIFACT]["sha256"])
    report = json.loads(report_raw)
    verify_stage_report(report, revision, run_id, attempt, version)
    if schema >= 6:
        from ci_installer_report import verify_summary
        verify_summary(report["installer_cases"], attempt, schema=schema)
        require(report["installer_cases"] == index["installer_cases"], "installer proof changed during promotion")

    specs = package_specs(schema)
    source = git_hashes(repo, revision, {member for files, _ in specs.values() for member in files.values()})
    archives = {}
    for name, (files, binaries) in specs.items():
        archive = read_archive(incoming, name, revision, files, binaries)
        actual = {"filename": archive.filename, "sha256": archive.sha256, "files_sha256": archive.files}
        require(actual == report["archives"][name], f"{name} differs from the archive tested in acceptance")
        require(all(archive.files[member] == source[path] for member, path in files.items()),
                f"{name} differs from the accepted source tree")
        archives[name] = archive

    bench, digest = loaded(incoming, "single-host-benchmark", BENCHMARK)
    require(digest == report["reports"]["host-benchmark"]["sha256"] and bench["source_commit"] == revision
            and bench["result"] == "passed" and bench["cleanup"] == "complete",
            "benchmark differs from the tested host archive or acceptance report")
    verify_host("host-benchmark", bench, archives[HOST])
    if distro:
        distribution = read_distribution(incoming / DISTRIBUTION, version, revision, run_id, attempt,
                                         archives[HOST].sha256, schema, repo)
        if schema >= 6:
            from release_distribution import chart_package
            require(report["chart_sha256"] == distribution["files"][chart_package(version)] and
                    report["sdk_compatibility"] == {"clients": distribution["clients"],
                                                   "baseline": distribution["previous_sdk_source"]},
                    "chart or SDK compatibility differs from the accepted distribution")
        require(disk_sha(incoming / DISTRIBUTION / DISTRIBUTION_RECEIPT) == report.get("distribution_sha256"),
                "distribution differs from the combined stage report")
    if schema >= 4:
        installer.verify(incoming, incoming / installer.ARTIFACT, version, revision, run_id, attempt,
                         repo, expected=report["installer"])
    if schema >= 5:
        packs = offline_deps.validate_records(report["installer"]["offline_dependency_packs"], version, revision, run_id, schema)
        facts = index.get("offline_acceptance", {})
        require(set(facts) == {offline_deps.label(ubuntu, mode) for ubuntu, mode in offline_deps.variants(schema)},
                "the release does not have each offline VM result")
        for item in packs.values():
            name = offline_deps.pack_artifact(item["ubuntu"], item["mode"])
            accepted = facts[offline_deps.label(item["ubuntu"], item["mode"])]
            require(index["artifacts"][name] == {"id": item["artifact_id"], "sha256": item["artifact_sha256"]}
                    and accepted["pack_sha256"] == item["sha256"] and valid_digest(accepted["report_sha256"]),
                    "the promoted pack is not the pack tested in the offline VM")
            pack = offline_deps.verify_pack(incoming / name, item)
            if schema >= 7 and item["ubuntu"] == "22.04" and item["mode"] == "k3s":
                with tempfile.TemporaryDirectory(dir=incoming) as folder:
                    offline_deps.export_storage(pack, Path(folder))
                    for image in offline_deps.STORAGE_ASSETS.values():
                        require(disk_sha(Path(folder) / image) == report["installer"]["assets"][image],
                                "storage image differs from the offline acceptance package")
    nvidia_raw, nvidia_sig, nvidia_summary = None, None, None
    if nvidia_packet:
        nvidia_raw, nvidia_sig = unpack_evidence(nvidia_packet)
        signer_sha256 = verify_signature(nvidia_raw, nvidia_sig, nvidia_key)
        nvidia_summary = verify_nvidia_report(
            nvidia_raw, repo=repo, revision=revision, repository=repository, stage_run_id=run_id,
            stage_run_attempt=attempt, archive=archives[KUBE],
        )
        nvidia_summary["signer_key_sha256"] = signer_sha256

    notes = subprocess.check_output(["git", "show", f"{revision}:docs/releases/{version}.md"], cwd=repo, timeout=15)
    require(0 < len(notes) <= 64 * 1024 and notes.strip(), "release notes missing from the accepted revision")
    stage_url = f"https://github.com/{repository}/actions/runs/{run_id}/attempts/{attempt}"
    output.mkdir()
    for name, archive in archives.items():
        root = incoming / (name + "-candidate")
        for filename in (archive.filename, archive.filename + ".sha256"):
            shutil.copyfile(root / filename, output / filename)
    if distro:
        for filename in sorted(distribution_files(version, schema) | {DISTRIBUTION_RECEIPT}):
            shutil.copyfile(incoming / DISTRIBUTION / filename, output / filename)
        require(disk_sha(output / DISTRIBUTION_RECEIPT) == report["distribution_sha256"],
                "release copy differs from the accepted distribution receipt")
    write(output / STAGE_REPORT, report_raw)
    if schema >= 4:
        entries = [installer.INSTALL, *installer.names(version)]
        if schema >= 6:
            entries.append(installer.NATIVE_ENTRY)
        if schema >= 7:
            entries.extend(offline_deps.STORAGE_ASSETS.values())
        for name in entries:
            shutil.copyfile(incoming / installer.ARTIFACT / name, output / name)
            require(disk_sha(output / name) == report["installer"]["assets"][name], "installer changed during promotion")
            if name == installer.NATIVE_ENTRY:
                (output / name).chmod(0o755)
    if schema >= 5:
        for item in packs.values():
            artifact = offline_deps.pack_artifact(item["ubuntu"], item["mode"])
            shutil.copyfile(incoming / artifact / item["filename"], output / item["filename"])
            offline_deps.verify_pack(output, item)
    shutil.copyfile(incoming / "single-host-benchmark" / BENCHMARK, output / BENCHMARK)
    source_url = f"https://github.com/{repository}/blob/{revision}/docs"
    trailer = (f"\n\nSource: `{revision}`. [Release acceptance, attempt {attempt}]({stage_url}).\n\n"
               f"[Runtime capabilities]({source_url}/runtime-capabilities.md) · "
               f"[Installation and upgrade]({source_url}/development/release.md).\n")
    if nvidia_raw is not None:
        write(output / NVIDIA_REPORT, nvidia_raw)
        write(output / NVIDIA_SIGNATURE, nvidia_sig)
        trailer += (f"\n[NVIDIA hardware acceptance](https://github.com/{repository}/releases/download/"
                    f"v{version}/{NVIDIA_REPORT}) and its lab signature are included.\n")
    write(output / NOTES, notes.rstrip() + trailer.encode())
    manifest = {**index, "format": schema, "version": version, "tag": "v" + version,
                "stage_url": stage_url, "files": digest_files(output, required_assets(version, schema)[0])}
    if nvidia_summary is not None:
        manifest["nvidia_pool"] = nvidia_summary
    write_json(output / MANIFEST, manifest)
    require(all(manifest["files"][archive.filename]["sha256"] == archive.sha256 for archive in archives.values())
            and manifest["files"][BENCHMARK]["sha256"] == digest,
            "release copy differs from the exact tested archive or benchmark")
    seal = digest_files(output, {MANIFEST})
    write(output / SUMS, checksum_text({**manifest["files"], **seal}))
    return seal[MANIFEST]["sha256"]


def load_payload(root, revision, repository, manifest_sha):
    require(valid_digest(manifest_sha), "invalid release manifest digest")
    file = root / MANIFEST
    require(file.is_file() and not file.is_symlink() and file.stat().st_size <= 64 * 1024
            and disk_sha(file) == manifest_sha, "release manifest changed after verification")
    data = json.loads(file.read_bytes())
    version = data["version"]
    require(type(data["format"]) is int and data["format"] in (1, 2, 3, 4, 5, 6, 7)
            and data["source_commit"] == revision and data["repository"] == repository
            and VERSION.fullmatch(version) and data["tag"] == "v" + version, "release identity mismatch")
    pool = data.get("nvidia_pool")
    require((pool is not None) == needs_nvidia(version), "missing or unexpected NVIDIA acceptance identity")
    if pool is not None:
        require(valid_digest(pool["signer_key_sha256"]), "invalid NVIDIA acceptance signer identity")
    content, expected = required_assets(version, data["format"])
    require({path.name for path in root.iterdir()} == expected, "unexpected release payload")
    assets = digest_files(root, expected)
    require(data["files"] == {name: assets[name] for name in content}
            and (root / SUMS).read_bytes() == checksum_text({name: assets[name] for name in expected - {SUMS}}),
            "release payload changed after verification")
    if data["format"] >= 5:
        offline = data.get("offline_acceptance", {})
        require(set(offline) == {offline_deps.label(ubuntu, mode) for ubuntu, mode in offline_deps.variants(data["format"])},
                "release manifest does not cover the offline VM cases")
        for ubuntu, mode in offline_deps.variants(data["format"]):
            accepted = offline[offline_deps.label(ubuntu, mode)]
            name = offline_deps.filename(version, ubuntu, mode)
            require(valid_digest(accepted["report_sha256"]) and
                    all(type(accepted.get(k)) is int and accepted[k] > 0 for k in ("job_id", "artifact_id", "attempt"))
                    and accepted["pack_sha256"] == assets[name]["sha256"],
                    "release dependency bytes do not match the offline acceptance summary")
    if data["format"] >= 6:
        from ci_installer_report import verify_summary
        verify_summary(data["installer_cases"], data["stage_run_attempt"], schema=data["format"])
        require(json.loads((root / STAGE_REPORT).read_bytes())["installer_cases"] == data["installer_cases"],
                "manifest omits the final installer evidence")
    return data, assets


class GitHub:
    def __init__(self, repository):
        require(REPO.fullmatch(repository), "invalid release repository")
        self.repository = repository
        self.prefix = f"repos/{repository}/"

    def request(self, path, method="GET", data=None, missing_ok=False, pages=False):
        args = ["gh", "api", "--method", method]
        if missing_ok:
            args.append("--include")
        if pages:
            args.extend(("--paginate", "--slurp"))
        if data is not None:
            args.extend(("--input", "-"))
        args.append(self.prefix + path)
        proc = subprocess.run(args, input=json.dumps(data).encode() if data is not None else None,
                              capture_output=True, timeout=60)
        if proc.returncode:
            if missing_ok and re.match(rb"^HTTP/\S+ 404(?:\s|$)", proc.stdout):
                return None
            raise ValueError(f"GitHub {method} {path} failed ({proc.returncode})")
        raw = proc.stdout
        if missing_ok:
            raw = re.split(rb"\r?\n\r?\n", raw, maxsplit=1)[1]
        return json.loads(raw)

    def report_zip(self, artifact_id):
        require(type(artifact_id) is int and artifact_id > 0, "invalid stage report artifact")
        return subprocess.check_output(["gh", "api", self.prefix + f"actions/artifacts/{artifact_id}/zip"], timeout=60)

    def upload(self, tag, paths):
        subprocess.run(["gh", "release", "upload", tag, "--repo", self.repository, *map(str, paths)],
                       check=True, timeout=600)


def inspect(api, revision, run_id, incoming, index_path, distribution=False, base=None, branch=None, approval=None,
            installers=False, offline=False, schema=7):
    identity(api.repository, revision, run_id)
    run = api.request(f"actions/runs/{run_id}")
    attempt = stage_identity(run, api.repository, revision, run_id, branch)
    pages = api.request(f"actions/runs/{run_id}/artifacts?per_page=100", pages=True)
    available = [item for page in pages for item in page["artifacts"]]
    bindings = stage_artifacts(available, run, revision, distribution, installers)
    report = bindings[STAGE_ARTIFACT]
    blob = api.report_zip(report["id"])
    accepted_report = json.loads(report_from_zip(blob, report["sha256"]))
    extra, offline_acceptance = {}, None
    if offline:
        extra, offline_acceptance = offline_deps.release_bindings(api, run, revision, accepted_report, available, schema)
        bindings.update(extra)
    incoming.mkdir()
    write(incoming / STAGE_ZIP, blob)
    index = {"repository": api.repository, "source_commit": revision, "stage_run_id": run_id,
             "stage_run_attempt": attempt, "artifacts": bindings}
    if base is not None:
        index["base_commit"] = base
        index["candidate_branch"] = branch
        index["approval_commit"] = approval
    if offline_acceptance is not None:
        index["offline_acceptance"] = offline_acceptance
    if "installer_cases" in accepted_report:
        from ci_installer_report import verify_summary
        summary = accepted_report["installer_cases"]
        verify_summary(summary, attempt, schema=schema)
        by_id = {item["id"]: item for item in available}
        for key, row in summary.items():
            item = by_id[row["artifact_id"]]
            require(not item["expired"] and item["digest"] == "sha256:" + row["artifact_sha256"]
                    and item["workflow_run"]["id"] == run["id"] and item["workflow_run"]["head_sha"] == revision,
                    f"{key}: installer receipt identity differs")
        for key, row in offline_acceptance.items():
            require(all(summary["offline-" + key][field] == row[field]
                        for field in ("report_sha256", "artifact_id", "job_id", "attempt")),
                    "the offline dependency proof differs from the final installer report")
        index["installer_cases"] = summary
    write_json(index_path, index)
    downloads = DOWNLOADED | ({DISTRIBUTION} if distribution else set()) | ({installer.ARTIFACT} if installers else set()) | set(extra)
    return ",".join(str(bindings[name]["id"]) for name in sorted(downloads))


def require_ref(ref, name, revision):
    require(ref is not None and ref["ref"] == name and ref["object"]["type"] == "commit"
            and ref["object"]["sha"] == revision,
            f"{name} does not point to the exact tested commit")


def release_assets(release, expected, notes, tag, prerelease):
    require(release["tag_name"] == tag and release["name"] == "GoldenHoop " + tag
            and release["body"].rstrip() == notes.rstrip() and release["prerelease"] is prerelease
            and type(release["draft"]) is bool and type(release["id"]) is int and release["id"] > 0,
            "an existing release differs from the certified release identity")
    seen = set()
    for asset in release["assets"]:
        name = asset["name"]
        require(name in expected and name not in seen and asset["state"] == "uploaded"
                and asset["size"] == expected[name]["bytes"] and asset["digest"] == "sha256:" + expected[name]["sha256"],
                f"release attachment differs: {name}")
        seen.add(name)
    missing = set(expected) - seen
    require(release["draft"] or not missing, "published release is missing a verified attachment")
    return missing


def version_rank(version):
    core, _, suffix = version.partition("-")
    kind, _, number = suffix.partition(".")
    return (*map(int, core.split(".")), ("alpha", "beta", "rc", "").index(kind), int(number or "0"))


def publish(api, root, revision, manifest_sha, nvidia_key=None, base=None, branch=None, approval=None):
    data, assets = load_payload(root, revision, api.repository, manifest_sha)
    require((data.get("base_commit"), data.get("candidate_branch"), data.get("approval_commit"))
            == (base, branch, approval), "release manifest differs from the verified release identity")
    run_id, attempt = data["stage_run_id"], data["stage_run_attempt"]
    require(stage_identity(api.request(f"actions/runs/{run_id}"), api.repository, revision, run_id, branch) == attempt,
            "stage run attempt changed after release preparation")
    if needs_nvidia(data["version"]):
        signer = verify_signature((root / NVIDIA_REPORT).read_bytes(), (root / NVIDIA_SIGNATURE).read_bytes(), nvidia_key)
        require(signer == data["nvidia_pool"]["signer_key_sha256"], "NVIDIA lab key changed after release preparation")
    def require_source_refs():
        main = api.request("git/ref/heads/main")
        current = main["object"]["sha"]
        require_ref(main, "refs/heads/main", current)
        require(GIT_SHA.fullmatch(current), "invalid main revision")
        if not approval:
            require_ref(main, "refs/heads/main", base or revision)
        elif current != approval:
            compare = api.request(f"compare/{approval}...{current}?per_page=1")
            require(compare["status"] == "ahead" and compare["merge_base_commit"]["sha"] == approval,
                    "main no longer contains the release approval revision")
        if branch:
            require_ref(api.request(f"git/ref/heads/{branch}"), "refs/heads/" + branch, revision)

    require_source_refs()

    tag = data["tag"]
    path = f"git/ref/tags/{tag}"
    label = "refs/tags/" + tag
    expected_url = f"https://github.com/{api.repository}/releases/tag/{tag}"
    notes, prerelease = (root / NOTES).read_text(encoding="utf-8"), "-" in data["version"]
    pages = api.request("releases?per_page=100", pages=True)
    releases = [value for page in pages for value in page]
    require(not any(not value["draft"] and value["tag_name"].startswith("v")
                    and VERSION.fullmatch(value["tag_name"][1:])
                    and version_rank(value["tag_name"][1:]) > version_rank(data["version"]) for value in releases),
            "a newer GoldenHoop version has already been published")
    matches = [value for value in releases if value["tag_name"] == tag]
    require(len(matches) <= 1, "ambiguous existing release tag")
    release = matches[0] if matches else None
    ref = api.request(path, missing_ok=True)
    if release is not None:
        require_ref(ref, label, revision)
        release_assets(release, assets, notes, tag, prerelease)
        if not release["draft"]:
            require(release["html_url"] == expected_url, "published release URL differs")
            return expected_url
    elif ref is None:
        api.request("git/refs", method="POST", data={"ref": label, "sha": revision})
    require_ref(api.request(path), label, revision)
    if release is None:
        release = api.request("releases", method="POST", data={
            "tag_name": tag, "target_commitish": revision, "name": "GoldenHoop " + tag,
            "body": notes, "draft": True, "prerelease": prerelease, "make_latest": "false",
        })
        require(release["draft"], "new release was not created as a draft")
    release_id = release["id"]
    missing = release_assets(release, assets, notes, tag, prerelease)
    if missing:
        api.upload(tag, [root / name for name in sorted(missing)])
    release_path = f"releases/{release_id}"
    draft = api.request(release_path)
    require(draft["id"] == release_id and draft["draft"] and not release_assets(draft, assets, notes, tag, prerelease),
            "draft attachments are not complete")
    require_ref(api.request(path), label, revision)
    require_source_refs()
    api.request(release_path, method="PATCH", data={"draft": False, "make_latest": "false" if prerelease else "true"})
    published = api.request(release_path)
    require(published["id"] == release_id and not published["draft"]
            and not release_assets(published, assets, notes, tag, prerelease), "published release readback differs")
    require_ref(api.request(path), label, revision)
    require(published["html_url"] == expected_url, "published release URL differs")
    return expected_url


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    probe = modes.add_parser("inspect")
    probe.add_argument("--stage-run", required=True)
    probe.add_argument("--incoming", required=True, type=Path)
    probe.add_argument("--index", required=True, type=Path)
    prepare_cmd = modes.add_parser("prepare")
    prepare_cmd.add_argument("--incoming", required=True, type=Path)
    prepare_cmd.add_argument("--index", required=True, type=Path)
    prepare_cmd.add_argument("--output", required=True, type=Path)
    publish_cmd = modes.add_parser("publish")
    publish_cmd.add_argument("--payload", required=True, type=Path)
    args = parser.parse_args()
    try:
        approval, repo = os.environ["GITHUB_SHA"], os.environ["GITHUB_REPOSITORY"]
        base = os.environ["RELEASE_BASE"]
        revision, branch = os.environ["RELEASE_REVISION"], os.environ["RELEASE_BRANCH"]
        require(os.environ["GITHUB_REF"] == "refs/heads/main", "release approval must run from main")
        require(all(GIT_SHA.fullmatch(sha) for sha in (base, approval, revision)) and REPO.fullmatch(repo)
                and re.fullmatch(r"release-candidates/v[0-9a-z.-]+/[1-9][0-9]{0,19}-[1-9][0-9]{0,19}", branch),
                "invalid release source, branch or repository")
        if args.mode == "inspect":
            schema = distribution_format(checkout_metadata(Path.cwd().resolve(), revision))
            ids = inspect(GitHub(repo), revision, args.stage_run, args.incoming, args.index,
                          schema >= 2, base, branch, approval, installers=schema >= 4, offline=schema >= 5, schema=schema)
            print(f"download_ids={ids}")
        elif args.mode == "prepare":
            require(args.index.stat().st_size <= 64 * 1024, "stage index too large")
            index = json.loads(args.index.read_bytes())
            require(index["repository"] == repo and index["source_commit"] == revision
                    and index["base_commit"] == base and index["candidate_branch"] == branch
                    and index["approval_commit"] == approval,
                    "stage index identity differs")
            digest = prepare(Path.cwd().resolve(), args.incoming, index, args.output,
                             os.environ.get("RELEASE_NVIDIA_EVIDENCE", ""), os.environ.get("RELEASE_NVIDIA_PUBLIC_KEY"))
            print(f"manifest_sha256={digest}")
        else:
            require(os.environ.get("GITHUB_ACTIONS") == "true", "publication requires the GitHub Actions release job")
            print(publish(GitHub(repo), args.payload, revision, os.environ["RELEASE_MANIFEST_SHA256"],
                          os.environ.get("RELEASE_NVIDIA_PUBLIC_KEY"), base, branch, approval))
    except (OSError, ValueError, KeyError, TypeError, IndexError, AttributeError, EOFError, subprocess.SubprocessError,
            tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"Release refused: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
