"""Run the two live contracts in the exact prepared NVIDIA acceptance installation."""

import argparse
import json
from pathlib import Path
import platform
import re
import subprocess
from types import SimpleNamespace

from kubernetes_bundle import Bundle
from kubernetes_nvidia_public_contract import Api, Contract, read_bounded, require, source_files
from kubernetes_nvidia_recovery_contract import OwnedWorker, RecoveryContract
from nvidia_stage_report import BASE_SOURCE, CHECKER, OPERATOR, RECOVERY_SOURCE, RUN_SOURCE, verify_report


PATHS = {"archive", "bundle", "runtime_config", "token_file", "postgres_url_file",
         "observer_kubeconfig", "operator_kubeconfig"}
STRINGS = {"installation", "node", "api_url", "image", "kube_context"}


def read_config(config):
    require(config.is_absolute() and config.is_file(), "preconfigure an absolute NVIDIA lab configuration path")
    raw = json.loads(read_bounded(config, 16 * 1024))
    require(set(raw) == PATHS | STRINGS | {"api_pid"} and type(raw["api_pid"]) is int and raw["api_pid"] > 1,
            "invalid NVIDIA lab configuration fields")
    require(all(isinstance(raw[key], str) and 0 < len(raw[key]) <= 4096 for key in PATHS | STRINGS),
            "invalid NVIDIA lab configuration values")
    for key in PATHS:
        path = Path(raw[key])
        require(path.is_absolute(), "NVIDIA lab paths must be explicit absolute paths")
        raw[key] = path.resolve(strict=True)
    require(re.fullmatch(r"[^\s]+@sha256:[a-f0-9]{64}", raw["image"]), "pin the NVIDIA candidate image by digest")
    return SimpleNamespace(**raw)


def run(args, bundle, api):
    worker = OwnedWorker(args, bundle, api)
    try:
        args.worker_pid = worker.start()
        lifecycle = Contract(args, bundle, api).run()
        worker.stop()
        recovery = RecoveryContract(args, bundle, api).run_recovery(worker)
        return lifecycle, recovery
    finally:
        if worker.child is not None:
            worker.stop()
            worker.health(False, 50)


def admission(args, bundle):
    runtime = json.loads(read_bounded(args.runtime_config, 1024 * 1024))
    scope = Path(runtime["scope"])
    writer = Path(runtime["writerKubeconfig"])
    require(scope.is_absolute() and writer.is_absolute(), "NVIDIA admission requires the candidate's absolute runtime paths")
    program = bundle.file(OPERATOR)
    result = subprocess.run(
        [str(program), "verify-nvidia-admission", "--scope", str(scope), "--writer-kubeconfig", str(writer),
         "--operator-kubeconfig", str(args.operator_kubeconfig)],
        capture_output=True, timeout=95, check=False,
    )
    require(result.returncode == 0 and 0 < len(result.stdout) <= 32 * 1024,
            "the candidate operator did not confirm server-side NVIDIA admission")
    return {"operator_sha256": bundle.file_hashes[OPERATOR], "receipt": json.loads(result.stdout)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, required=True)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--stage-run", required=True)
    parser.add_argument("--stage-attempt", type=int, required=True)
    parser.add_argument("--output", type=Path, required=True)
    options = parser.parse_args()
    require(__debug__ and platform.system() == "Linux" and platform.machine() == "x86_64",
            "the hardware stage requires Linux x86-64 with bundle assertions enabled")
    require(re.fullmatch(r"[1-9][0-9]{0,19}", options.stage_run) and options.stage_attempt > 0,
            "invalid exact M6 run or attempt")
    require(not options.output.exists() and options.output.parent.is_dir(), "hardware stage output must be new")
    revision, repository = options.revision, options.repository
    require(re.fullmatch(r"[0-9a-f]{40}", revision) and re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository),
            "invalid exact candidate source or repository")
    args = read_config(options.config)
    bundle = Bundle.verify(args.archive, args.bundle, revision)
    extra = tuple(sorted(RUN_SOURCE - BASE_SOURCE))
    fingerprints = source_files(revision, extra)
    api = Api(args.api_url, read_bounded(args.token_file, 1024).decode("ascii").strip())
    admission_proof = admission(args, bundle)
    lifecycle, recovery = run(args, bundle, api)
    require(source_files(bundle.revision, extra) == fingerprints, "NVIDIA acceptance source files changed")
    lifecycle["source_files_sha256"] = {path: fingerprints[path] for path in BASE_SOURCE}
    recovery["source_files_sha256"] = {path: fingerprints[path] for path in RECOVERY_SOURCE}
    report = {"contract": "goldenhoop-nvidia-stage", "result": "passed", "repository": repository,
              "source_commit": revision, "m6_stage_run": options.stage_run,
              "m6_stage_attempt": options.stage_attempt, "source_files_sha256": fingerprints,
              "candidate_archive_sha256": bundle.archive_sha256, "checker_sha256": bundle.file_hashes[CHECKER],
              "image": args.image, "admission": admission_proof, "lifecycle": lifecycle, "recovery": recovery}
    raw = (json.dumps(report, indent=2, sort_keys=True) + "\n").encode()
    verify_report(raw, repo=Path(__file__).resolve().parents[1], revision=revision, repository=repository,
                  stage_run_id=options.stage_run,
                  stage_run_attempt=options.stage_attempt,
                  archive=SimpleNamespace(sha256=bundle.archive_sha256, files=bundle.file_hashes))
    with options.output.open("xb") as stream:
        stream.write(raw)


if __name__ == "__main__":
    main()
