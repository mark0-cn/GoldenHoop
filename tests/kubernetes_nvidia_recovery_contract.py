"""Accept GPU exhaustion and worker restart on a dedicated live installation."""

import argparse
import json
from pathlib import Path
import platform
import re
import signal
import subprocess
import time
from uuid import UUID, uuid4

from kubernetes_bundle import Bundle
from kubernetes_nvidia_public_contract import (
    Api, BODY_LIMIT, Contract, PROFILE, read_bounded, require, source_files, uuid,
)


GPU = "nvidia.com/gpu"
ALLOCATION = "podallocations.goldenhoop.io"
POOL_SELECTOR = "goldenhoop.io.node-restriction.kubernetes.io/nvidia-gpu"


class KubernetesReader:
    def __init__(self, kubeconfig, context, private):
        require(re.fullmatch(r"[a-z0-9-]{1,63}", private["namespace"]), "invalid acceptance namespace")
        self.flags = ["kubectl", f"--kubeconfig={kubeconfig.resolve(strict=True)}", f"--context={context}"]
        self.namespace = private["namespace"]
        observed = self.get("namespace", self.namespace, scoped=False)
        require(observed and observed["metadata"]["uid"] == private["namespaceUid"],
                "Kubernetes reader does not see the exact acceptance namespace")

    def get(self, kind, name, *, scoped=True):
        namespace = [f"--namespace={self.namespace}"] if scoped else []
        command = [*self.flags, *namespace, "get", kind, name, "--ignore-not-found", "-o", "json"]
        result = subprocess.run(command, timeout=18, capture_output=True, check=False)
        require(result.returncode == 0 and len(result.stdout) <= BODY_LIMIT,
                f"Kubernetes could not read the original {kind} observation")
        return json.loads(result.stdout) if result.stdout.strip() else None


def shortage_receipt(allocation, pod, sandbox, private):
    name = "ghp-" + UUID(sandbox).hex
    spec, metadata = allocation["spec"], allocation["metadata"]
    require(metadata["name"] == name and metadata["namespace"] == private["namespace"]
            and spec["installationId"] == private["installationId"] and spec["sandboxId"] == sandbox
            and spec["generation"] == 1 and spec["isolation"] == "gvisor" and spec["gpuCount"] == 1
            and spec["image"] == private["image"]
            and spec["runtimeClass"] == private["runtimeClass"] and spec["runtimeClassUid"] == private["runtimeClassUid"],
            "waiting allocation did not retain its original GPU request")
    pod_spec, pod_meta, status = pod["spec"], pod["metadata"], pod.get("status", {})
    owners = [owner for owner in pod_meta.get("ownerReferences", []) if owner.get("controller")]
    require(pod_meta["name"] == name and pod_meta["namespace"] == private["namespace"]
            and len(owners) == 1 and owners[0]["name"] == name
            and owners[0]["kind"] == "PodAllocation" and owners[0]["apiVersion"] == "goldenhoop.io/v1alpha1"
            and owners[0]["uid"] == metadata["uid"]
            and pod_spec["runtimeClassName"] == private["runtimeClass"],
            "waiting Pod belongs to a different runtime or allocation")
    (workload,) = (container for container in pod_spec["containers"] if container["name"] == "workload")
    require(workload["image"] == private["image"] and pod_spec.get("nodeSelector", {}).get(POOL_SELECTOR) == "true"
            and workload["resources"]["requests"].get(GPU) == "1"
            and workload["resources"]["limits"].get(GPU) == "1"
            and not pod_spec.get("nodeName") and status.get("phase") in (None, "Pending")
            and not status.get("containerStatuses") and not status.get("initContainerStatuses"),
            "waiting request lost its device constraint or started a workload")
    for condition in status.get("conditions", []):
        if (condition["type"], condition["status"], condition.get("reason")) == (
            "PodScheduled", "False", "Unschedulable"
        ) and f"insufficient {GPU}" in condition.get("message", "").lower():
            require(not pod_spec.get("schedulingGates"), "a gated Pod does not prove device exhaustion")
            return {"allocationUid": uuid(metadata["uid"]), "podUid": uuid(pod_meta["uid"]),
                    "runtimeClass": pod_spec["runtimeClassName"], "gpuRequest": 1,
                    "phase": "Pending", "condition": "Unschedulable", "shortage": GPU}
    return None


class OwnedWorker:
    """Signal only the exact child process created for this acceptance run."""

    def __init__(self, args, bundle, api):
        self.api, self.installation = api, uuid(args.installation)
        binary = bundle.file("bin/goldenhoopd")
        self.command = [str(binary), "worker", "--runtime", "kubernetes", "--kubernetes-config",
                        str(args.runtime_config.resolve(strict=True)), "--postgres-url-file",
                        str(args.postgres_url_file.resolve(strict=True))]
        self.child = None

    def health(self, ready, seconds, check_child=False):
        def matches(value):
            require(value["installation_id"] == self.installation, "API installation changed during recovery")
            if check_child:
                status = self.child.poll()
                require(status is None, f"the candidate worker exited before readiness: {status}")
            return value["worker_ready"] is ready
        return self.api.wait("/healthz", matches, seconds)

    def start(self, seconds=650):
        require(self.child is None or self.child.poll() is not None, "the original test worker is still live")
        self.health(False, 50)
        self.child = subprocess.Popen(self.command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                      stderr=subprocess.DEVNULL)
        deadline = time.monotonic() + seconds
        self.health(True, seconds, check_child=True)
        def available(profiles):
            require(self.child.poll() is None, "the original candidate worker exited after registration")
            return any(profile["id"] == PROFILE and profile["availability"] == "available" for profile in profiles)
        self.api.wait("/v1/profiles", available, max(1, deadline - time.monotonic()))
        return self.child.pid

    def stop(self, *, crash=False):
        if self.child is None or self.child.poll() is not None:
            require(not crash, "the original test worker already exited")
            return
        if crash:
            self.child.kill()
        else:
            self.child.terminate()
        try:
            status = self.child.wait(timeout=25)
        except subprocess.TimeoutExpired:
            self.child.kill()
            status = self.child.wait(timeout=10)
        if crash:
            require(status == -signal.SIGKILL, "the owned worker did not die from the test signal")
        return status


class RecoveryContract(Contract):
    def exercise_exhaustion(self, profile, private, original):
        reader = KubernetesReader(self.args.observer_kubeconfig, self.args.kube_context, private)
        request = self.sandbox_request(profile, private["image"], 1)
        sandbox, key, operation = self.submit(request)
        operation_id = uuid(operation["id"])
        name = "ghp-" + UUID(sandbox).hex
        deadline = time.monotonic() + 70
        proof = None
        while time.monotonic() < deadline:
            live = self.api.exchange("GET", f"/v1/sandboxes/{sandbox}")
            require(live["id"] == sandbox and live["profile"] == PROFILE and live["gpu_count"] == 1
                    and live["state"] in ("pending", "starting"),
                    "GPU exhaustion did not preserve the original pending request")
            allocation = reader.get(ALLOCATION, name)
            pod = reader.get("pod", name)
            if allocation and pod:
                proof = shortage_receipt(allocation, pod, sandbox, private)
                if proof:
                    break
            time.sleep(.5)
        require(proof is not None, "the scheduler did not confirm a shortage of NVIDIA devices")
        require(self.api.exchange("GET", f"/v1/operations/{operation_id}")["state"] in ("pending", "running"),
                "the waiting create operation already settled before collection")
        termination = self.terminate(sandbox)
        require(reader.get("pod", name) is None and reader.get(ALLOCATION, name) is None,
                "the original waiting Pod or allocation remains")
        delayed = self.api.exchange("POST", "/v1/sandboxes", request, key, status=202)
        require(delayed["sandbox"]["id"] == sandbox and delayed["sandbox"]["cleanup"] == "complete"
                and delayed["sandbox"]["state"] == "terminated" and delayed["operation"]["id"] == operation_id
                and reader.get("pod", name) is None and reader.get(ALLOCATION, name) is None,
                "delayed admission reopened the collected pending request")
        del self.owned[sandbox]
        self.settled.add(sandbox)
        require(self.checker_json("--observe-sandbox", original["sandboxId"]) == original,
                "the full-pool holder changed while the waiting request was collected")
        return {"sandbox_id": sandbox, "scheduler": proof, "create_operation": operation_id,
                "termination_operation": termination, "pod_and_allocation_absent": True}

    def run_recovery(self, worker):
        self.args.worker_pid = worker.start()
        initial = self.processes()
        profile = self.ready_profile()
        private, count, devices = self.verified_capacity()
        image = private["image"]
        try:
            trial = self.start_trial(profile, image, count)
            _, _, sandbox, _, original = trial
            before, cuda_before, first_devices = self.execute(sandbox, count)
            require(first_devices == devices, "the holder did not receive the original full GPU set")
            exhaustion = self.exercise_exhaustion(profile, private, original)

            exit_status = worker.stop(crash=True)
            self.args.worker_pid = worker.start(seconds=100)
            recovered = self.processes()
            require(recovered["api"] == initial["api"] and recovered["worker"] != initial["worker"],
                    "did not observe replacement of the original worker alone")
            recovery_profile = self.ready_profile(gpu=False)
            self.api.exchange("POST", "/v1/sandboxes", self.sandbox_request(recovery_profile, image, 1),
                              str(uuid4()), status=422, code="unsupported_capability")
            require(self.checker_json("--observe-sandbox", sandbox) == original,
                    "the worker restart changed the original GPU allocation")
            after, cuda_after, recovered_devices = self.execute(sandbox, count)
            require(recovered_devices == devices and after["id"] != before["id"],
                    "the replacement worker did not execute on the original GPU set")
            holder = self.finish_trial(trial)

            worker.stop()
            self.args.worker_pid = worker.start()
            drained = self.processes()
            require(drained["api"] == initial["api"] and drained["worker"] != recovered["worker"],
                    "did not observe a fresh worker after confirmed collection")
            restored = self.trial(self.ready_profile(), image, count, devices)
            require(restored["original"]["native"]["podUid"] != original["native"]["podUid"]
                    and restored["original"]["native"]["runtimeId"] != original["native"]["runtimeId"],
                    "restored admission reused the old native workload identity")
            require(self.processes() == drained, "candidate processes changed during restored admission")
        except BaseException:
            if worker.child is not None and worker.child.poll() is not None and self.owned:
                self.args.worker_pid = worker.start(seconds=100)
            self.collect_on_error()
            raise
        return {"contract": "kubernetes-nvidia-recovery", "result": "passed",
                "source_commit": self.bundle.revision, "candidate_archive_sha256": self.bundle.archive_sha256,
                "checker_sha256": self.bundle.file_hashes["bin/goldenhoop-kube-nvidia-check"],
                "private": private, "initial": initial, "recovered": recovered, "after_drain": drained,
                "exhaustion": exhaustion, "holder": holder, "original_execution": before,
                "original_cuda": cuda_before, "recovered_execution": after, "recovered_cuda": cuda_after,
                "worker_crash_exit_status": exit_status, "new_gpu_disabled_on_recovery": True,
                "fresh_after_drain": restored}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("archive", "bundle", "runtime-config", "token-file", "postgres-url-file", "observer-kubeconfig", "report"):
        parser.add_argument("--" + flag, type=Path, required=True)
    for flag in ("revision", "installation", "node", "api-url", "image", "kube-context"):
        parser.add_argument("--" + flag, required=True)
    parser.add_argument("--api-pid", type=int, required=True)
    args = parser.parse_args()
    require(__debug__, "acceptance must run with bundle verification assertions enabled")
    require(platform.system() == "Linux" and platform.machine() == "x86_64", "NVIDIA recovery acceptance uses Linux x86-64")
    require(not args.report.exists() and args.report.parent.is_dir(), "choose a new report beside an existing directory")
    require(re.fullmatch(r"[^\s]+@sha256:[a-f0-9]{64}", args.image), "pin the candidate NVIDIA image by digest")
    bundle = Bundle.verify(args.archive, args.bundle, args.revision)
    sources = ("tests/kubernetes_nvidia_recovery_contract.py",)
    fingerprints = source_files(bundle.revision, sources)
    api = Api(args.api_url, read_bounded(args.token_file, 1024).decode("ascii").strip())
    contract = RecoveryContract(args, bundle, api)
    worker = OwnedWorker(args, bundle, api)
    try:
        report = contract.run_recovery(worker)
    finally:
        if worker.child is not None:
            worker.stop()
            worker.health(False, 50)
    require(source_files(bundle.revision, sources) == fingerprints, "candidate acceptance sources changed")
    report["source_files_sha256"] = fingerprints
    with args.report.open("x", encoding="utf-8") as stream:
        json.dump(report, stream, indent=2, sort_keys=True)
        stream.write("\n")


if __name__ == "__main__":
    main()
