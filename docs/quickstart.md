# Run your first sandbox

Install the [Python SDK from PyPI](https://pypi.org/project/goldenhoop/0.1.0b1/)
to create a sandbox, write a file, run a command, and verify cleanup. You can
connect to a running service or start the released service locally with Docker.

[简体中文](quickstart.zh-CN.md) · [Rust Quick Start](quickstart-rust.md)

If your release includes `goldenhoop-install.sh`, the [interactive installer](interactive-installation.md) also supports desktop, offline and cluster setups.

<!-- pages:shared start -->

## 1. Start the local service

<a name="start-local-service"></a>

<a name="docker-compose"></a>

### Recommended: start the release with Docker Compose

Use Linux x86-64 with Docker Engine, Compose v2, Bash, curl, jq, OpenSSL, tar and sha256sum.
Choose a [release](https://github.com/mark0-cn/GoldenHoop/releases) that lists
`goldenhoop-docker.sh` and `goldenhoop-compose.yaml` under **Assets**. In a new empty directory, set
`GOLDENHOOP_VERSION` to its exact Git tag **including the v**, as shown in
the release notes. **v0.1.0-beta.1 predates the server image:** for that tag,
use the [native installation below](#download-release).

The launcher pulls two tags from [Docker Hub](https://hub.docker.com/r/hlmark0/goldenhoop):
`server-` followed by the tag for the API, worker and CLI, and the unprefixed
tag for the sandbox agent. You do not need a host binary or a source checkout.
Leave port 18080 free. This example opts into `local-runc-dev` for trusted
workloads. For isolation with gVisor, first [register runsc with the host's Docker Engine](single-host-installation.md#prerequisites), omit `--trusted-local`
and use `local-gvisor` in the SDK example instead.

<!-- snippet:source compose-start -->
```bash
if [ -z "${GOLDENHOOP_VERSION:-}" ]; then read -rp 'GoldenHoop release tag (with v): ' GOLDENHOOP_VERSION; fi
curl -fsSL --retry 3 --proto '=https' \
  "https://github.com/mark0-cn/GoldenHoop/releases/download/${GOLDENHOOP_VERSION:?set the release tag}/goldenhoop-docker.sh" -o goldenhoop-docker.sh &&
  bash ./goldenhoop-docker.sh up "$GOLDENHOOP_VERSION" --trusted-local
```
<!-- /snippet -->

The API listens on the host's loopback address. Only the worker has access
to the host Docker socket. Keep the private `.env` file for restarts; do not
generate a new token each time. In the same directory, check that your
chosen profile reports `available`. If startup is still in progress, repeat
the last command; use `docker compose logs api worker` for diagnostics.

<!-- snippet:source compose-client -->
```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
export GOLDENHOOP_ENDPOINT=http://127.0.0.1:18080
GOLDENHOOP_API_TOKEN=$(sed -n 's/^GOLDENHOOP_API_TOKEN=//p' .env)
export GOLDENHOOP_API_TOKEN
goldenhoop() { docker compose exec -T api goldenhoop "$@"; }
goldenhoop profiles | jq '.[] | {id, availability, reason}'
```
<!-- /snippet -->

Continue with [the Python SDK](quickstart.md#2-install-the-python-sdk) or [the Rust SDK](quickstart-rust.md#create-the-cargo-project).
Use the SDK version listed in your release notes. Skip the native installation below.

### Other ways to connect

**Already have a service?** In Bash, enter your endpoint and token below, then
go straight to step 2 for your SDK. The example uses the `local-runc-dev`
profile and a cached `debian:bookworm-slim` image for a trusted demo. If your
service uses another profile or image, substitute the values from its operator.

```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
read -rp 'GoldenHoop endpoint: ' GOLDENHOOP_ENDPOINT
read -rsp 'GoldenHoop API token: ' GOLDENHOOP_API_TOKEN; printf '\n'
export GOLDENHOOP_ENDPOINT GOLDENHOOP_API_TOKEN
```

**Installing directly on the host?** Use Ubuntu 24.04 x86-64 with a working Docker Engine,
Bash, curl, jq, OpenSSL, tar and sha256sum. Your user must be able to run
Docker commands. Leave port `18080` free and use the same Bash shell throughout.
This demo enables Docker's `runc` for trusted tasks; see
[Choose a runtime](choose-runtime.md) for other isolation options.

<a name="1-get-the-release-and-build-its-agent-image"></a>

<a name="build-the-host-binaries-and-agent-from-source"></a>
<a name="download-release"></a>

### Download the host programs and pull the Docker agent

Use the [v0.1.0-beta.1 release](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-beta.1).
The Linux archive contains the API, worker and CLI. The
[Docker Hub image](https://hub.docker.com/r/hlmark0/goldenhoop) supplies the
agent that the worker uses inside sandboxes; pulling it alone does not start
an API server. The commands check the archive checksum and Docker image ID
against the same release. Continue only after they succeed.

<!-- snippet:source service-load -->
```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
release_tag=v0.1.0-beta.1
release_url="https://github.com/mark0-cn/GoldenHoop/releases/download/$release_tag"
archive=goldenhoop-host-linux-amd64.tar.gz
receipt="$demo/GOLDENHOOP-DISTRIBUTION.json"
agent_tag="hlmark0/goldenhoop:$release_tag"
bin_dir="$demo/host/bin"

agent_image=$(
  set -euo pipefail
  cd "$demo"
  curl -fsSL --retry 3 "$release_url/GOLDENHOOP-DISTRIBUTION.json" -o "$receipt"
  agent_config=$(jq -er --arg v "${release_tag#v}" 'select(.version == $v) | .image_id' "$receipt")
  curl -fsSL --retry 3 "$release_url/$archive" -o "$archive"
  digest=$(jq -er '.host_archive_sha256' "$receipt")
  printf '%s  %s\n' "$digest" "$archive" | sha256sum --strict --check >&2
  mkdir host
  tar -xzf "$archive" -C host
  docker pull --platform linux/amd64 "$agent_tag" >&2
  local_id=$(docker image inspect --format '{{.Id}}' "$agent_tag")
  if [ "$local_id" != "$agent_config" ]; then
    # A containerd-backed Engine may address this image by its manifest digest.
    pin="hlmark0/goldenhoop@$local_id"
    docker image inspect --format '{{json .RepoDigests}}' "$local_id" | jq -e --arg p "$pin" 'index($p) != null' >/dev/null
    test "$(docker manifest inspect "$pin" | jq -er '.config.digest')" = "$agent_config"
  fi
  docker pull --platform linux/amd64 debian:bookworm-slim >&2
  printf '%s\n' "$local_id"
)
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
export PATH="$bin_dir:$PATH"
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
Install into a virtual environment. The pin below matches the native beta demo; for a newer service image, use the pip version in its release notes.

<!-- snippet:source python-install -->
```bash
python3 -m venv "$demo/venv" &&
  "$demo/venv/bin/python" -m pip install 'goldenhoop==0.1.0b1'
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

If you installed the host CLI, create and delete a separate test sandbox on the same service:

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

**Docker Compose:** Once your sandboxes report `cleanup: complete`, run
`docker compose down` in the installation directory. This stops the services
and preserves the database and artifacts. Restart with `docker compose up -d`
using the same directory and `.env`. Remove the example files in `$demo`
when finished. The process and volume commands below apply only to the native installation.

If you used an existing service, remove only your temporary `$demo` directory
and leave the service running. If you started the service in step 1, wait
for sandbox cleanup to complete, then stop the two processes and remove
the demo files and its agent volume. Both pulled images stay in Docker's cache.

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
export PATH="$demo_original_path"
case "$demo" in /tmp/goldenhoop-demo.????????) rm -rf -- "$demo";; esac
unset GOLDENHOOP_API_TOKEN GOLDENHOOP_ENDPOINT demo_original_path
```
<!-- /snippet -->

<!-- /pages:shared -->

Next: [explore examples](examples.md), [use the other clients](clients.md),
[choose a runtime for deployment](choose-runtime.md), or
[run the quickstart from source](development/verification.md#run-the-quickstart-from-source) when contributing.
