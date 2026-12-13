# Run your first sandbox with Python

[简体中文](quickstart.zh-CN.md) · [Rust quickstart](quickstart-rust.md)

Use Python 3.11+ with `venv` and Bash. The example writes a file, runs `cat`, reads the file back and checks cleanup. For PowerShell, use the [Windows instructions](clients.md#python).

<!-- pages:shared start -->

## 1. Connect to a service

Pick **one** path and keep the same Bash shell. Each path creates a temporary directory named by `$demo`.

- **Installed a standard sandbox with the wizard?** Read the local settings below.
- **Have an API URL and token?** [Enter the connection details](quickstart.md#existing-service).
- **Starting from scratch?** [Install GoldenHoop](getting-started.md) or [start a temporary demo](quickstart.md#start-local-service).

<a name="managed-service"></a>

### On the installation host

For a wizard-managed Docker + gVisor installation, read the available image from the installation receipt. This requires `sudo` and `jq`. Keep the token private.

<!-- snippet:source managed-client -->
```bash
dir=/var/lib/goldenhoop-installer/docker
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX) &&
GOLDENHOOP_PROFILE=$(sudo jq -er '.profile | select(. == "local-gvisor")' "$dir/receipt") &&
GOLDENHOOP_IMAGE=$(sudo jq -er '.workload_image | select(test("^sha256:[0-9a-f]{64}$"))' "$dir/receipt") &&
GOLDENHOOP_API_TOKEN=$(sudo sed -n 's/^GOLDENHOOP_API_TOKEN=//p' "$dir/.env") &&
test -n "$GOLDENHOOP_API_TOKEN" &&
export GOLDENHOOP_ENDPOINT=http://127.0.0.1:18080 GOLDENHOOP_API_TOKEN GOLDENHOOP_PROFILE GOLDENHOOP_IMAGE
```
<!-- /snippet -->

Continue only if the command succeeds. For a missing receipt or a different runtime, use the settings provided by the operator.

<a name="existing-service"></a>

### With an existing service

Use the API base URL, a token with sandbox creation, execution, read and delete access, an [available profile](clients.md) and an image already prepared by the operator. The examples need `/bin/cat` and the CLI example uses `/bin/echo`.

<!-- snippet:source existing-client -->
```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
read -rp 'API URL: ' GOLDENHOOP_ENDPOINT
read -rsp 'API token: ' GOLDENHOOP_API_TOKEN
printf '\n'
read -rp 'Profile: ' GOLDENHOOP_PROFILE
read -rp 'Image: ' GOLDENHOOP_IMAGE
export GOLDENHOOP_ENDPOINT GOLDENHOOP_API_TOKEN GOLDENHOOP_PROFILE GOLDENHOOP_IMAGE
```
<!-- /snippet -->

<!-- /pages:shared -->

## 2. Install the Python SDK

The version below matches the [published installer](download.md#installer). For other versions, use the exact SDK pin in the release notes.

<!-- snippet:source python-install -->
```bash
python3 -m venv "$demo/venv" &&
  "$demo/venv/bin/python" -m pip install 'goldenhoop==0.1.0b4'
```
<!-- /snippet -->

## 3. Create and use a sandbox

Save this as `$demo/quickstart.py`.

<!-- snippet:source python-example -->
```python
import os
from goldenhoop import Client, Command, CreateSandbox

spec = CreateSandbox(os.environ["GOLDENHOOP_PROFILE"], os.environ["GOLDENHOOP_IMAGE"], ttl_seconds=300)
with Client(os.environ["GOLDENHOOP_ENDPOINT"], os.environ["GOLDENHOOP_API_TOKEN"]) as client:
    with client.lease(spec) as box:
        message = b"Hello from GoldenHoop\n"
        client.write_file(box.id, "hello.txt", message)
        result = client.run(box.id, Command(["/bin/cat", "/workspace/hello.txt"]))
        if result.execution["state"] != "succeeded" or result.stdout != message:
            raise RuntimeError(f"Command failed in {box.id}")
        if client.read_file(box.id, "hello.txt") != message:
            raise RuntimeError(f"File mismatch in {box.id}")
    record = client.sandbox(box.id)
    if record["state"] != "terminated" or record["cleanup"] != "complete":
        raise RuntimeError(f"Cleanup unconfirmed for {box.id}")
    print(result.stdout.decode(), end="")
    print("Sandbox cleanup: complete")
```
<!-- /snippet -->

Run it in the same shell.

<!-- snippet:source python-run -->
```bash
"$demo/venv/bin/python" "$demo/quickstart.py"
```
<!-- /snippet -->

Expected output after the command and cleanup succeed

<!-- snippet:include expected-output -->
```text
Hello from GoldenHoop
Sandbox cleanup: complete
```
<!-- /snippet -->

The lease closes even if the command fails. If the SDK raises `CleanupError`, check its `sandbox_id` and keep the worker running until cleanup completes.

<a name="3-create-run-and-delete"></a>

## 4. Try the CLI (optional)

This creates a separate sandbox. Use the host CLI or the function from the Compose demo. On the wizard-managed Docker host, first make the bundled CLI available in this shell.

```bash
goldenhoop() {
  sudo docker compose -p goldenhoop-managed --env-file "$dir/.env" \
    -f "$dir/compose.yaml" exec -T api goldenhoop "$@"
}
```

With the profile and image from step 1, run the following commands.

<!-- snippet:source cli-run -->
```bash
(
  set -euo pipefail
  id=$(goldenhoop create --profile "$GOLDENHOOP_PROFILE" --image "$GOLDENHOOP_IMAGE" \
    --ttl 300 | jq -er '.sandbox.id')
  status=0
  goldenhoop exec "$id" -- /bin/echo 'Hello from GoldenHoop' || status=$?
  goldenhoop delete "$id" >/dev/null
  goldenhoop get "$id" | jq -er 'select(.state == "terminated" and .cleanup == "complete") | .cleanup'
  exit "$status"
)
```
<!-- /snippet -->

Look for `Hello from GoldenHoop`, then `complete`. If cleanup is pending, [check the installation](operations.md) before stopping the worker.

<!-- pages:shared finish -->

<a name="start-local-service"></a>
<a name="1-start-the-local-service"></a>

## Optional demo service for trusted tasks

If you already have a service, [finish the example](quickstart.md#finish-local-demo). For a disposable test, choose **either** Compose or the native host programs. Both use Docker’s `local-runc-dev` profile and a cached `debian:bookworm-slim` image. Use the [standard installer](download.md) for gVisor isolation.

Prepare Linux x86-64 with Docker Engine, Bash, curl, jq, OpenSSL, tar and sha256sum. The current user needs Docker access. Leave `127.0.0.1:18080` free.

<a name="docker-compose"></a>

### Docker Compose

Use Compose v2 in an empty directory. The launcher pulls the API and worker from the server image and loads the matching sandbox agent. The v0.1.0-beta.1 release predates the server image. For that version use the [native host programs](quickstart.md#download-release).

<!-- snippet:source compose-start -->
```bash
(
  set -euo pipefail
  release_tag=v0.1.0-beta.4
  base="https://github.com/mark0-cn/GoldenHoop/releases/download/$release_tag"
  curl -fsSL --retry 3 --proto '=https' "$base/goldenhoop-docker.sh" -o goldenhoop-docker.sh
  curl -fsSL --retry 3 --proto '=https' "$base/SHA256SUMS" |
    awk '$2 == "goldenhoop-docker.sh" {print; n++} END {exit n != 1}' |
    sha256sum --strict -c -
  bash ./goldenhoop-docker.sh up "$release_tag" --trusted-local
)
```
<!-- /snippet -->

Keep the generated `.env` for restarts. In the same directory, configure the client and check the available profiles.

<!-- snippet:source compose-client -->
```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
export GOLDENHOOP_ENDPOINT=http://127.0.0.1:18080
export GOLDENHOOP_PROFILE=local-runc-dev GOLDENHOOP_IMAGE=debian:bookworm-slim
GOLDENHOOP_API_TOKEN=$(sed -n 's/^GOLDENHOOP_API_TOKEN=//p' .env)
export GOLDENHOOP_API_TOKEN
goldenhoop() { docker compose exec -T api goldenhoop "$@"; }
goldenhoop profiles | jq '.[] | {id, availability, reason}'
```
<!-- /snippet -->

When `local-runc-dev` shows `available`, continue with [Python](quickstart.md#2-install-the-python-sdk) or [Rust](quickstart-rust.md#create-the-cargo-project). If needed, inspect `docker compose logs api worker`.

<a name="1-get-the-release-and-build-its-agent-image"></a>
<a name="build-the-host-binaries-and-agent-from-source"></a>
<a name="download-release"></a>

### Native host programs

On Ubuntu 24.04 x86-64, download the host archive and verify its SHA-256 and the agent image identity against the same distribution receipt.

<!-- snippet:source service-load -->
```bash
demo=$(mktemp -d /tmp/goldenhoop-demo.XXXXXXXX)
release_tag=v0.1.0-beta.4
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

Continue after verification succeeds. Both processes share a temporary SQLite database. The API listens on loopback.

<!-- snippet:source service-start -->
```bash
demo_original_path=$PATH
export PATH="$bin_dir:$PATH"
export GOLDENHOOP_API_TOKEN="$(openssl rand -hex 32)"
export GOLDENHOOP_ENDPOINT=http://127.0.0.1:18080
export GOLDENHOOP_PROFILE=local-runc-dev GOLDENHOOP_IMAGE=debian:bookworm-slim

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

<!-- snippet:source service-profiles -->
```bash
goldenhoop profiles | jq '.[] | {id, availability, reason}'
```
<!-- /snippet -->

Wait for `local-runc-dev` to report `available`, then run [Python](quickstart.md#2-install-the-python-sdk) or [Rust](quickstart-rust.md#create-the-cargo-project). If startup fails, check `$demo/api.log` and `$demo/worker.log`.

<a name="finish-local-demo"></a>

## Finish the demo

Wait for sandbox cleanup before stopping a temporary service.

- **Existing or wizard-managed service** — Leave it running. Remove your example files from `$demo`, then close the shell to clear the token.
- **Temporary Compose service** — Run `docker compose down` in the demo directory. Keep its `.env` file and volumes to restart with `docker compose up -d`.
- **Temporary native service** — In the shell where you started the two processes, run the following block. It removes the demo files and the agent volume for this installation.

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
unset GOLDENHOOP_API_TOKEN GOLDENHOOP_ENDPOINT GOLDENHOOP_PROFILE GOLDENHOOP_IMAGE demo_original_path
```
<!-- /snippet -->

<!-- /pages:shared -->

[More examples](examples.md) · [Manage an installation](operations.md) · [Verify a source checkout](development/verification.md#run-the-quickstart-from-source)
