"""Consumer-side check; run without the source checkout on PYTHONPATH."""
from importlib.metadata import version
import os
import sys

from goldenhoop import Client, Command, CreateSandbox


def main():
    if version("goldenhoop") != sys.argv[1]:
        raise RuntimeError("wrong installed Python SDK version")
    with Client(os.environ["GOLDENHOOP_ENDPOINT"], os.environ["GOLDENHOOP_API_TOKEN"]) as client:
        with client.lease(CreateSandbox("local-runc-dev", "debian:bookworm-slim", ttl_seconds=120)) as sandbox:
            sandbox_id = sandbox.id
            client.write_file(sandbox_id, "hello.txt", b"goldenhoop\n")
            result = client.run(sandbox_id, Command(["/bin/cat", "/workspace/hello.txt"]))
            if (result.execution["state"], result.stdout) != ("succeeded", b"goldenhoop\n"):
                raise RuntimeError("Python SDK command failed")
            if client.read_file(sandbox_id, "hello.txt") != b"goldenhoop\n":
                raise RuntimeError("Python SDK file round trip failed")
        if client.sandbox(sandbox_id)["cleanup"] != "complete":
            raise RuntimeError("Python SDK cleanup incomplete")


if __name__ == "__main__":
    main()
