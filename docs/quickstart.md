# Run your first sandbox

Create a sandbox, run a command in it, and confirm that GoldenHoop
collects it. This local demo uses Docker's `runc` runtime for trusted
workloads. See [runtime selection](choose-runtime.md) to choose a deployment.

[简体中文](quickstart.zh-CN.md)

**Before you start:** Use Ubuntu 24.04 on x86-64 with Docker Engine and a
user who can run Docker commands. You'll need Bash, Git, curl, jq, and
OpenSSL. The release binaries require glibc 2.38 or newer. Leave localhost
port `18080` free and run the commands in the same Bash shell. The first
Docker build downloads dependencies and may take a few minutes.

## 1. Get the release and build its agent image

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
git -C "$demo/source" sparse-checkout set crates images/agent
agent_image="goldenhoop-agent:$(basename "$demo")"
docker build --build-arg VALIDATE_WORKSPACE=0 \
  -f "$demo/source/images/agent/Dockerfile" -t "$agent_image" "$demo/source"
docker pull debian:bookworm-slim
```

## 2. Start the API and worker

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

## 3. Create, run and delete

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

Next: [connect a client](clients.md) or [choose a runtime and deploy it](choose-runtime.md).
