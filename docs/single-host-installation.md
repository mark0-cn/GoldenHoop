# Install GoldenHoop on one Linux host

This package runs the loopback API under `goldenhoop-api` and the local
Docker worker as root. Only the worker can access the Docker daemon. It
uses SQLite metadata and local artifact storage, and requires a configured
gVisor Docker runtime named `runsc`. The worker will not use ordinary
containers as a fallback. See [Install gVisor for Docker](https://gvisor.dev/docs/user_guide/install/)
and [native Firecracker installation](firecracker-installation.md) for the
distinct runtime prerequisites.

On a fresh Linux x86-64 host with systemd, Docker and gVisor, verify the
archive against the SHA-256 published with the trusted release. Extract
into a new directory, then run the following from that directory. The
candidate CI workflow produces the same layout and checksum manifest.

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

Load the trusted release's agent image, and put its immutable reference in
the root-owned `0600` `/etc/goldenhoop/worker.env`. Use an image name with a
digest or an already verified local image ID:

```text
GOLDENHOOP_AGENT_IMAGE=registry.example/goldenhoop-agent@sha256:<verified-agent-digest>
```

Start the services and check the actual API:

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now goldenhoop-api.service goldenhoop-worker.service
curl --fail http://127.0.0.1:8080/healthz
sudo sh -ec 'printf "header = \"Authorization: Bearer %s\"\n" "$(cat /etc/goldenhoop/bootstrap-token)"' \
  | curl --config - --fail http://127.0.0.1:8080/v1/profiles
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
bootstrap credential on an application upgrade. Do not run the fresh
installation steps over an existing installation without a documented
backup and [offline migration preflight](single-host-upgrade.md).

The first check is an authenticated `local-gvisor` profile with
`availability: available`. A service process starting by itself is not
proof that the configured runtime works. The `single-host-install` gate
installs the built archive into a fresh runner, executes a command and
captures a file on gVisor, restarts both services, and requires collection
of the original runtime and artifact. It also records [lifecycle timings](lifecycle-benchmark.md)
in a separate artifact. Full upgrade, Kubernetes
installation and release verification are separate gates.
