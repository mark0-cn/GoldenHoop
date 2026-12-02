# Run your first sandbox

Start GoldenHoop locally, then use the Python SDK to create a sandbox,
write a file, run a command, and verify cleanup. The local demo uses
Docker's `runc` runtime for trusted workloads.

[简体中文](quickstart.zh-CN.md) · [Rust Quick Start](quickstart-rust.md)

**Before you start:** Use Ubuntu 24.04 on x86-64 with Docker Engine and a
user who can run Docker commands. You'll need Bash, Git, curl, jq, and
OpenSSL. The release binaries require glibc 2.38 or newer. Leave localhost
port `18080` free and run the commands in the same Bash shell. The first
Docker build downloads dependencies and may take a few minutes.

## 1. Start the local service

<a name="1-get-the-release-and-build-its-agent-image"></a>

### Get the release and build its agent image

Download the alpha binaries and verify both the archive and its contents:

```bash
release=v0.1.0-alpha.1
archive=goldenhoop-host-linux-amd64.tar.gz
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
mkdir "$demo/bundle"

url="https://github.com/mark0-cn/GoldenHoop/releases/download/$release"
curl -fL "$url/$archive" -o "$demo/bundle/$archive"
curl -fL "$url/$archive.sha256" -o "$demo/bundle/$archive.sha256"
(cd "$demo/bundle" && sha256sum -c "$archive.sha256" &&
  tar -xzf "$archive" && sha256sum -c SHA256SUMS)
```

Once the checks pass, build the agent from the matching release tag.
Docker needs the agent and workload images locally before it can start a sandbox.

```bash
git -c advice.detachedHead=false clone --depth 1 --filter=blob:none --sparse --branch "$release" \
  https://github.com/mark0-cn/GoldenHoop.git "$demo/source"
git -C "$demo/source" sparse-checkout set crates images/agent sdk/python
agent_image="goldenhoop-agent:$(basename "$demo")"
docker build --build-arg VALIDATE_WORKSPACE=0 \
  -f "$demo/source/images/agent/Dockerfile" -t "$agent_image" "$demo/source"
docker pull debian:bookworm-slim
```

<a name="2-start-the-api-and-worker"></a>

### Start the API and worker

The API accepts authenticated requests on localhost. The worker runs the
sandboxes and uses a private SQLite database shared with the API.
The demo's database, logs and artifacts stay in its temporary directory.

```bash
export PATH="$demo/bundle/bin:$PATH"
export GOLDENHOOP_API_TOKEN="$(openssl rand -hex 32)"
export GOLDENHOOP_ENDPOINT=http://127.0.0.1:18080

goldenhoopd --database "$demo/control.db" api --bind 127.0.0.1:18080 \
  >"$demo/api.log" 2>&1 &
api_pid=$!
installation_id=$(printf 'header = "Authorization: Bearer %s"\n' "$GOLDENHOOP_API_TOKEN" |
  curl --config - -fs --noproxy 127.0.0.1 --retry 15 --retry-connrefused --retry-delay 1 \
    "$GOLDENHOOP_ENDPOINT/healthz" | jq -er '.installation_id')

env -u GOLDENHOOP_API_TOKEN goldenhoopd --database "$demo/control.db" worker \
  --agent-image "$agent_image" --allow-runc-development \
  --artifact-backend local --artifact-root "$demo/artifacts" \
  >"$demo/worker.log" 2>&1 &
worker_pid=$!
```

Check that `local-runc-dev` shows `available`. If the worker is still
starting, run this again after a few seconds. If the API does not start,
check `$demo/api.log`. If the profile stays unavailable, check
`$demo/worker.log`.

```bash
goldenhoop profiles | jq '.[] | {id, availability, reason}'
```

Continue below for Python, or use the same service with the
[Rust Quick Start](quickstart-rust.md).

## 2. Install the Python SDK

Use Python 3.11 or newer with `venv` (`python3-venv` on Ubuntu).
Install from the same release checkout in a virtual environment inside
the demo directory. The SDK and its dependencies stay in that environment.

```bash
python3 -m venv "$demo/venv"
"$demo/venv/bin/python" -m pip install "$demo/source/sdk/python"
```

## 3. Create and use a sandbox

In the demo directory (`$demo`), save this as `quickstart.py`:

```python
import os

from goldenhoop import Client, Command, CreateSandbox

with Client(
    os.environ["GOLDENHOOP_ENDPOINT"],
    os.environ["GOLDENHOOP_API_TOKEN"],
) as client:
    spec = CreateSandbox("local-runc-dev", "debian:bookworm-slim", ttl_seconds=300)
    with client.lease(spec) as sandbox:
        sandbox_id = sandbox.id
        message = b"Hello from GoldenHoop\n"
        client.write_file(sandbox_id, "hello.txt", message)

        result = client.run(sandbox_id, Command(["/bin/cat", "/workspace/hello.txt"]))
        if result.execution["state"] != "succeeded" or result.stdout != message:
            raise RuntimeError("The sandbox command did not return the expected output")
        if client.read_file(sandbox_id, "hello.txt") != message:
            raise RuntimeError("The sandbox file did not match")
        print(result.stdout.decode(), end="")

    record = client.sandbox(sandbox_id)
    if record["state"] != "terminated" or record["cleanup"] != "complete":
        raise RuntimeError(f"Cleanup has not completed for sandbox {sandbox_id}")
    print("Sandbox cleanup: complete")
```

In the same Bash shell, run it:

```bash
"$demo/venv/bin/python" "$demo/quickstart.py"
```

Expected output:

```text
Hello from GoldenHoop
Sandbox cleanup: complete
```

The lease waits for sandbox cleanup on exit, even if the code in it raises
an error. If the SDK reports `CleanupError`, use its sandbox ID to check
cleanup and leave the worker and database in place until it is confirmed.

<a name="3-create-run-and-delete"></a>

## 4. Try the CLI (optional)

With the same service running, create and delete a separate test sandbox:

```bash
sandbox_id=$(goldenhoop create --profile local-runc-dev --image debian:bookworm-slim --ttl 300 | jq -er '.sandbox.id')
goldenhoop exec "$sandbox_id" -- /bin/echo 'Hello from GoldenHoop'
goldenhoop delete "$sandbox_id" >/dev/null
goldenhoop get "$sandbox_id" | jq -r '.cleanup'
```

You should see `Hello from GoldenHoop` and then `complete`. The latter
confirms that the sandbox was collected. If deletion fails, leave the
worker and database in place so the worker can finish cleanup.

## Finish the demo

After cleanup is complete, stop both processes and remove the files,
volume and image created for this demo.

```bash
kill "$api_pid" "$worker_pid"
wait "$api_pid" "$worker_pid" 2>/dev/null || true

if [ -n "$installation_id" ]; then
  for volume in $(docker volume ls -q --filter "label=dev.goldenhoop.installation=$installation_id"); do
    labels=$(docker volume inspect --format '{{index .Labels "dev.goldenhoop.installation"}} {{index .Labels "dev.goldenhoop.role"}}' "$volume")
    if [ "$labels" = "$installation_id agent-bundle" ]; then
      docker volume rm "$volume"
    fi
  done
fi
docker image rm "$agent_image"
case "$demo" in /tmp/goldenhoop-demo.????????) rm -rf -- "$demo";; esac
unset GOLDENHOOP_API_TOKEN GOLDENHOOP_ENDPOINT
```

Next: [explore examples](examples.md), [use the other clients](clients.md),
or [choose a runtime for deployment](choose-runtime.md).
