"""Read-only self-test. Do not log endpoint credentials or task contents."""
import hashlib
import importlib.util
from pathlib import Path
import json
import shutil
import sys
from urllib.error import HTTPError
from discover import discover, read_service


def main():
    result = {"cli_present": bool(shutil.which("goldenhoop")),
              "python_sdk_present": bool(importlib.util.find_spec("goldenhoop"))}
    try:
        report = discover()
        manifest = read_service(manifest=True)
        if manifest["schema_version"] != report["schema_version"] or manifest["version"] != report["server_version"]:
            raise ValueError("server and Skill version mismatch")
        root = Path(__file__).resolve().parents[1]
        changed = []
        for entry in manifest["files"]:
            path = (root / entry["path"]).resolve()
            if not path.is_relative_to(root) or not path.is_file() or path.stat().st_size != entry["bytes"]:
                changed.append(entry["path"])
            elif hashlib.sha256(path.read_bytes()).hexdigest() != entry["sha256"]:
                changed.append(entry["path"])
        result.update(skill_current=not changed, changed_files=changed, bundle_sha256=manifest["sha256"])
        if changed:
            result["error"] = "Skill update available. Verify the bundle before updating."
        result.update(schema_version=report["schema_version"], server_version=report["server_version"],
                      global_access=report["global_access"], environments=[x["name"] for x in report["environments"]],
                      tasks={x["id"]: x["reason"] or "ready" for x in report["actions"]})
    except KeyError as error:
        result["error"] = "missing " + str(error.args[0])
    except HTTPError as error:
        result["error"] = {401: "credential rejected", 403: "read denied", 404: "check server version or prefix"}.get(error.code, "request failed")
        result["http_status"] = error.code
    except (OSError, ValueError):
        result["error"] = "check endpoint, trusted certificate and protocol compatibility"
    print(json.dumps(result, ensure_ascii=False))
    return int("error" in result)


if __name__ == "__main__":
    sys.exit(main())
