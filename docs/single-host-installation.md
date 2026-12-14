# Install GoldenHoop on one Linux host

[简体中文](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/single-host-installation.zh-CN.md)

For your first installation, choose **1 Single-host sandbox** in the [interactive installer](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/interactive-installation.md#single-host). For a temporary trusted demo, see the [Docker Compose quickstart](quickstart.md#docker-compose).

Use this guide to run `local-gvisor` under systemd on a Linux host. The API listens on loopback as `goldenhoop-api`. The worker runs as root and accesses Docker. Metadata lives in SQLite and retained files stay on local storage. For an existing installation, [prepare an offline upgrade](single-host-upgrade.md).

## Prerequisites

- A Linux x86-64 host with systemd, Docker Engine, Bash, curl, jq, OpenSSL,
  tar, sha256sum and glibc 2.35 or newer for beta.5 and later (beta.4 requires 2.38).
- [gVisor installed for Docker](https://gvisor.dev/docs/user_guide/install/),
  with `runsc` registered as a Docker runtime. The worker does not fall back
  to `runc`.
- Access to GitHub Releases and Docker Hub to fetch the host bundle, matching
  agent image, and workload image before starting the services.

## Install and configure

For a **new installation**, run the [release download and image pull](quickstart.md#download-release)
on the execution host. Stop after that code block: systemd will start the
API and worker here. Keep the same shell; `bin_dir` points to the verified
binaries, and `agent_image` identifies the verified image in the local Docker
daemon. For an existing installation, follow the [offline upgrade procedure](single-host-upgrade.md).

```sh
service_dir=$(dirname "$bin_dir")
sudo systemd-sysusers "$service_dir/sysusers.d/goldenhoop.conf"
sudo install -d -o root -g root -m 0755 /usr/local/libexec/goldenhoop
sudo install -d -o root -g root -m 0700 /etc/goldenhoop
sudo install -m 0755 "$bin_dir/goldenhoopd" /usr/local/libexec/goldenhoop/goldenhoopd
sudo install -m 0755 "$bin_dir/goldenhoop" /usr/local/bin/goldenhoop
sudo install -m 0644 "$service_dir/systemd/goldenhoop-api.service" "$service_dir/systemd/goldenhoop-worker.service" /etc/systemd/system/
openssl rand -hex 32 | sudo sh -ec 'set -C; umask 077; cat > /etc/goldenhoop/bootstrap-token'
```

Give the worker the verified image ID. This creates a root-only environment
file and refuses to overwrite an existing configuration:

```sh
printf 'GOLDENHOOP_AGENT_IMAGE=%s\n' "${agent_image:?download and verify the agent first}" |
  sudo sh -ec 'set -C; umask 077; cat > /etc/goldenhoop/worker.env'
```

By default, the API listens on `127.0.0.1:8080`. A root-owned
`/etc/goldenhoop/api.env` can set `GOLDENHOOP_LISTEN` to a different
loopback address or port. Use a local TLS reverse proxy to expose it to
authorized remote clients. Systemd copies the bootstrap token privately
to the API process; it is not supplied as a service environment value or
to a workload. The worker keeps existing expiration and reconciliation
work independent of API restarts.

`/var/lib/goldenhoop-api/control.db` is the API user's private SQLite
database. The root worker reads the same database; its artifacts live in
`/var/lib/goldenhoop-worker/artifacts`. Preserve both directories and the
bootstrap credential on an application upgrade.

Start the services:

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now goldenhoop-api.service goldenhoop-worker.service
```

After verifying the installation below, you can remove the temporary download
directory (`$demo`). Keep the Docker images: the installed worker still uses them.

## Verify the installation

From the execution host, query the API and its runtime profiles using the
bootstrap token. If you changed the loopback address or port, use the
configured endpoint.

```sh
sudo sh -ec 'printf "header = \"Authorization: Bearer %s\"\n" "$(cat /etc/goldenhoop/bootstrap-token)"' \
  | curl --config - --fail --noproxy 127.0.0.1 --write-out '\n' \
    http://127.0.0.1:8080/healthz http://127.0.0.1:8080/v1/profiles
```

1. The authenticated `/healthz` request succeeds and reports `worker_ready: true`.
2. `/v1/profiles` lists `local-gvisor` with `availability: available`.
3. With the [CLI](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/clients.md#cli),
   create a test sandbox on `local-gvisor` using the cached workload image.
   Run a simple command and check its exit status and output. Delete the
   test sandbox even if the command fails. Its `goldenhoop get` result
   should report `state: terminated` and `cleanup: complete`.

## Troubleshoot

- **`401` from the API:** Check the client token and service URL. The
  health and profile endpoints require authentication too.
- **Worker not ready or `local-gvisor` unavailable:** Read `reason` if the
  profile is listed, then check the worker unit's journal. Verify that
  Docker has `runsc` registered and can resolve the pinned agent image.
- **Create or cleanup fails:** Check that the workload image is cached.
  Keep the worker and its database in place while any accepted sandbox
  is still being collected.

The installed-service check covers command execution, worker and API
restarts, and sandbox and artifact collection. See the
[runtime matrix](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/runtime-capabilities.md)
for tested configurations and the
[lifecycle benchmark](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/lifecycle-benchmark.md)
for measured timings.
