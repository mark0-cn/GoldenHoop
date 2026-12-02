# Install GoldenHoop on one Linux host

Use this guide to run the `local-gvisor` profile as a service on one
Linux host. The API listens on loopback under `goldenhoop-api`; only the
worker runs as root and accesses Docker. This setup uses SQLite metadata
and local artifact storage.

## Prerequisites

- A Linux x86-64 host with systemd, Docker Engine, and glibc 2.38 or newer
  for the published alpha. The published bundle was tested on Ubuntu 24.04.
- [gVisor installed for Docker](https://gvisor.dev/docs/user_guide/install/),
  with `runsc` registered as a Docker runtime. The worker does not fall back
  to `runc`.
- A GoldenHoop agent image built from the same release, and a workload
  image already cached in Docker on the execution host.

## Install and configure

Download `goldenhoop-host-linux-amd64.tar.gz` and its `.sha256` file from
the [release](https://github.com/mark0-cn/GoldenHoop/releases/tag/v0.1.0-alpha.1).
Follow the [download and checksum steps](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/quickstart.md#1-get-the-release-and-build-its-agent-image),
then run the following from the freshly extracted bundle directory. For an
existing installation, use the [offline upgrade procedure](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/single-host-upgrade.md).

```sh
sha256sum --check SHA256SUMS
sudo systemd-sysusers "$PWD/sysusers.d/goldenhoop.conf"
sudo install -d -o root -g root -m 0755 /usr/local/libexec/goldenhoop
sudo install -d -o root -g root -m 0700 /etc/goldenhoop
sudo install -m 0755 bin/goldenhoopd /usr/local/libexec/goldenhoop/goldenhoopd
sudo install -m 0755 bin/goldenhoop /usr/local/bin/goldenhoop
sudo install -m 0644 systemd/goldenhoop-api.service systemd/goldenhoop-worker.service /etc/systemd/system/
openssl rand -hex 32 | sudo sh -ec 'set -C; umask 077; cat > /etc/goldenhoop/bootstrap-token'
```

The alpha archive includes the binaries and service files. Build the
agent image from the matching release tag as shown in the
[quickstart](https://github.com/mark0-cn/GoldenHoop/blob/main/docs/quickstart.md#1-get-the-release-and-build-its-agent-image), or use
an equivalent image built and verified for that release. Put its
registry digest reference or verified local image ID in the root-owned
`0600` `/etc/goldenhoop/worker.env`:

```text
GOLDENHOOP_AGENT_IMAGE=registry.example/goldenhoop-agent@sha256:<verified-agent-digest>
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
