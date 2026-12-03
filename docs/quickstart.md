# Run your first sandbox

Start GoldenHoop locally, then use the Python SDK to create a sandbox,
write a file, run a command, and verify cleanup. The local demo uses
Docker's `runc` runtime for trusted workloads.

[简体中文](quickstart.zh-CN.md) · [Rust Quick Start](quickstart-rust.md)

<!-- pages:shared start -->

## 1. Start the local service

<a name="start-local-service"></a>

**Before you start:** Use Ubuntu 24.04 on x86-64 with Docker Engine and a
user who can run Docker commands. You'll need Bash, Git, curl, jq, OpenSSL,
Rust installed with rustup, and a C compiler and linker (`build-essential`
on Ubuntu). Leave localhost port `18080` free and use the same Bash shell
throughout the demo.

This walkthrough builds from `main` by default. For published packages and
their supported configurations, see [GitHub Releases](https://github.com/mark0-cn/GoldenHoop/releases).

<a name="1-get-the-release-and-build-its-agent-image"></a>

### Build the host binaries and agent from source

This builds the API, CLI and Docker agent from the same checkout. Continue
only after all commands succeed. For a different isolation runtime, see
[Choose a runtime](choose-runtime.md).

<!-- snippet:source service-load -->
```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
git clone --no-local --depth 1 --no-tags \
  "${GOLDENHOOP_QUICKSTART_SOURCE:-https://github.com/mark0-cn/GoldenHoop.git}" "$demo/source"
(cd "$demo/source" && cargo build --locked --target-dir "$demo/target" \
  -p goldenhoop-control --bin goldenhoopd -p goldenhoop-cli --bin goldenhoop)

agent_ref="goldenhoop-quickstart:${demo##*.}"
docker build --build-arg VALIDATE_WORKSPACE=0 --label "dev.goldenhoop.quickstart=$demo" \
  -f "$demo/source/images/agent/Dockerfile" -t "$agent_ref" "$demo/source"
agent_image=$(docker image inspect --format '{{.Id}}' "$agent_ref")
docker pull debian:bookworm-slim
```
<!-- /snippet -->

<a name="2-start-the-api-and-worker"></a>

### Start the API and worker

The API accepts authenticated requests on localhost. The worker runs the
sandboxes and uses a private SQLite database shared with the API.
The demo's database, logs and artifacts stay in its temporary directory.

<!-- snippet:source service-start -->
```bash
demo_original_path=$PATH
export PATH="$demo/target/debug:$PATH"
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
<!-- /snippet -->

Check that `local-runc-dev` shows `available`. If the worker is still
starting, run this again after a few seconds. If the API does not start,
check `$demo/api.log`. If the profile stays unavailable, check
`$demo/worker.log`.

<!-- snippet:source service-profiles -->
```bash
goldenhoop profiles | jq '.[] | {id, availability, reason}'
```
<!-- /snippet -->

<!-- /pages:shared -->

Continue below for Python, or use the same service with the
[Rust Quick Start](quickstart-rust.md).

## 2. Install the Python SDK

Use Python 3.11 or newer with `venv` (`python3-venv` on Ubuntu).
Install the SDK from the same checkout into the demo's virtual environment.

<!-- snippet:source python-install -->
```bash
python3 -m venv "$demo/venv" &&
  "$demo/venv/bin/python" -m pip install "$demo/source/sdk/python"
```
<!-- /snippet -->

## 3. Create and use a sandbox

In the demo directory (`$demo`), save this as `quickstart.py`:

<!-- snippet:source python-example -->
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
<!-- /snippet -->

In the same Bash shell, run it:

<!-- snippet:source python-run -->
```bash
"$demo/venv/bin/python" "$demo/quickstart.py"
```
<!-- /snippet -->

Expected output:

<!-- snippet:include expected-output -->
```text
Hello from GoldenHoop
Sandbox cleanup: complete
```
<!-- /snippet -->

The lease waits for sandbox cleanup on exit, even if the code in it raises
an error. If the SDK reports `CleanupError`, use its sandbox ID to check
cleanup and leave the worker and database in place until it is confirmed.

<a name="3-create-run-and-delete"></a>

## 4. Try the CLI (optional)

With the same service running, create and delete a separate test sandbox:

<!-- snippet:source cli-run -->
```bash
sandbox_id=$(goldenhoop create --profile local-runc-dev --image debian:bookworm-slim --ttl 300 | jq -er '.sandbox.id')
goldenhoop exec "$sandbox_id" -- /bin/echo 'Hello from GoldenHoop'
goldenhoop delete "$sandbox_id" >/dev/null
goldenhoop get "$sandbox_id" | jq -r '.cleanup'
```
<!-- /snippet -->

You should see `Hello from GoldenHoop` and then `complete`. The latter
confirms that the sandbox was collected. If deletion fails, leave the
worker and database in place so the worker can finish cleanup.

<!-- pages:shared finish -->

## Finish the demo

<a name="finish-local-demo"></a>

After cleanup is complete, stop both processes and remove the files
and volumes owned by this demo. This removes the demo's agent image and
keeps the shared workload image in Docker's cache.

<!-- snippet:source service-finish -->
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
if [ -n "$agent_ref" ] &&
  [ "$(docker image inspect --format '{{index .Config.Labels "dev.goldenhoop.quickstart"}}' "$agent_ref" 2>/dev/null)" = "$demo" ]; then
  docker image rm "$agent_ref"
fi
export PATH="$demo_original_path"
case "$demo" in /tmp/goldenhoop-demo.????????) rm -rf -- "$demo";; esac
unset GOLDENHOOP_API_TOKEN GOLDENHOOP_ENDPOINT demo_original_path
```
<!-- /snippet -->

<!-- /pages:shared -->

Next: [explore examples](examples.md), [use the other clients](clients.md),
or [choose a runtime for deployment](choose-runtime.md).
