FROM rust:1.100.1-bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85 AS build
ENV CARGO_BUILD_JOBS=2
WORKDIR /src
COPY rust-toolchain.toml ./
RUN apt-get update && apt-get install -y --no-install-recommends musl-tools \
    && rm -rf /var/lib/apt/lists/* \
    && rustup component add clippy rustfmt \
    && rustup target add x86_64-unknown-linux-musl
COPY Cargo.toml Cargo.lock rustfmt.toml ./
COPY crates ./crates
COPY spec/domain.openapi.json ./spec/domain.openapi.json
ARG VALIDATE_WORKSPACE=1
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,id=goldenhoop-rust-target,target=/src/target \
    # Source contexts can restore mtimes older than shared target artifacts.
    # Refresh all workspace inputs before Cargo decides what can be reused.
    find crates -type f -exec touch {} + \
    && if [ "$VALIDATE_WORKSPACE" = "1" ]; then \
         cargo fmt --all --check \
         && cargo clippy --locked --workspace --all-targets -- -D warnings \
         && cargo test --locked --workspace -- --test-threads=2; \
       elif [ "$VALIDATE_WORKSPACE" != "0" ]; then exit 64; fi

# Each final image pulls in only its own executable stages. The common
# validation stage remains a dependency of every source build.
FROM build AS agent-binary
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,id=goldenhoop-rust-target,target=/src/target,sharing=locked \
    find crates -type f -exec touch {} + \
    && cargo build --locked --release --target x86_64-unknown-linux-musl -p goldenhoop-agent \
    && cp target/x86_64-unknown-linux-musl/release/goldenhoop-agent /goldenhoop-agent

FROM build AS egress-binary
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,id=goldenhoop-rust-target,target=/src/target,sharing=locked \
    find crates -type f -exec touch {} + \
    && cargo build --locked --release --target x86_64-unknown-linux-musl -p goldenhoop-egress \
    && cp target/x86_64-unknown-linux-musl/release/goldenhoop-egress /goldenhoop-egress

FROM build AS init-binary
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,id=goldenhoop-rust-target,target=/src/target,sharing=locked \
    find crates -type f -exec touch {} + \
    && cargo build --locked --release --target x86_64-unknown-linux-musl -p goldenhoop-init \
    && cp target/x86_64-unknown-linux-musl/release/goldenhoop-init /goldenhoop-init

FROM build AS image-builder-binary
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,id=goldenhoop-rust-target,target=/src/target,sharing=locked \
    find crates -type f -exec touch {} + \
    && cargo build --locked --release --target x86_64-unknown-linux-musl -p goldenhoop-image-builder \
    && cp target/x86_64-unknown-linux-musl/release/goldenhoop-image-builder /goldenhoop-image-builder
FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS host-egress
LABEL dev.goldenhoop.egress="host-netfilter"
RUN apt-get update && apt-get install -y --no-install-recommends nftables ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=egress-binary /goldenhoop-egress /usr/local/bin/goldenhoop-egress
ENTRYPOINT ["/usr/local/bin/goldenhoop-egress"]

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS agent-environment
LABEL dev.goldenhoop.agent.libc="musl"
RUN apt-get update && apt-get install -y --no-install-recommends python3 ca-certificates \
    && ln -s /usr/bin/python3 /usr/local/bin/python && python --version \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 1000 workload && useradd --uid 1000 --gid 1000 --no-create-home workload \
    && mkdir -p /workspace /run/goldenhoop \
    && chown 1000:1000 /workspace && chmod 2770 /workspace
ENV GOLDENHOOP_ISOLATED_AGENT=1
WORKDIR /workspace
ENTRYPOINT ["/usr/local/bin/goldenhoop-agent", "serve"]

FROM agent-environment AS agent-base
COPY --from=agent-binary /goldenhoop-agent /usr/local/bin/goldenhoop-agent

# The opt-in probe uses the glibc CUDA driver supplied by the node's CDI setup.
FROM build AS nvidia-probe-build
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,id=goldenhoop-rust-target,target=/src/target \
    test "$(uname -m)" = x86_64 \
    && cargo build --locked --release -p goldenhoop-agent --example nvidia_probe \
    && install -m 0555 /src/target/release/examples/nvidia_probe /goldenhoop-nvidia-probe

FROM agent-base AS nvidia-agent
LABEL dev.goldenhoop.gpu-probe="nvidia-v1"
COPY --from=nvidia-probe-build --chmod=0555 /goldenhoop-nvidia-probe /usr/local/libexec/goldenhoop-nvidia-probe

FROM agent-base AS microvm-rootfs
LABEL dev.goldenhoop.microvm="rootfs"
COPY --from=init-binary /goldenhoop-init /sbin/goldenhoop-init
COPY images/microvm/guest.json /etc/goldenhoop/guest.json
ENTRYPOINT ["/sbin/goldenhoop-init"]

# The desktop workload is opt-in; it uses only guest-local display and VNC sockets.
FROM microvm-rootfs AS microvm-desktop
LABEL dev.goldenhoop.desktop="xfce"
RUN apt-get update && apt-get install -y --no-install-recommends \
        at-spi2-core dbus-daemon fonts-dejavu-core gir1.2-atspi-2.0 mousepad python3-gi \
        chromium chromium-sandbox firefox-esr fonts-wqy-zenhei python3-websocket ca-certificates \
        gir1.2-gtk-3.0 x11-utils x11vnc xauth xdotool xfdesktop4 xfwm4 xterm xvfb \
    && rm -rf /var/lib/apt/lists/*
COPY --chmod=0555 images/microvm/desktop/desktop.py /usr/local/bin/goldenhoop-desktop

# An installed runtime takes its executables from the verified package context.
# The ordinary agent and microvm-rootfs targets continue to build from source.
FROM agent-environment AS packaged-agent
COPY --from=goldenhoop_bundle /bin/goldenhoop-agent /usr/local/bin/goldenhoop-agent

FROM packaged-agent AS packaged-microvm-rootfs
LABEL dev.goldenhoop.microvm="rootfs"
COPY --from=goldenhoop_bundle /bin/goldenhoop-init /sbin/goldenhoop-init
COPY --from=goldenhoop_bundle /config/microvm-guest.json /etc/goldenhoop/guest.json
ENTRYPOINT ["/sbin/goldenhoop-init"]

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS image-builder
LABEL dev.goldenhoop.image-builder="offline-ext4-v1"
RUN apt-get update && apt-get install -y --no-install-recommends e2fsprogs \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /input /output /opt/goldenhoop
COPY --from=agent-binary /goldenhoop-agent /opt/goldenhoop/agent
COPY --from=init-binary /goldenhoop-init /opt/goldenhoop/init
COPY --from=image-builder-binary /goldenhoop-image-builder /usr/local/bin/goldenhoop-image-builder
RUN chmod 0555 /opt/goldenhoop/agent /opt/goldenhoop/init /usr/local/bin/goldenhoop-image-builder \
    && /usr/local/bin/goldenhoop-image-builder inventory > /opt/goldenhoop/inventory.json \
    && /usr/local/bin/goldenhoop-image-builder rootfs-inventory > /opt/goldenhoop/rootfs-inventory.json \
    && /usr/local/bin/goldenhoop-image-builder volume-inventory > /opt/goldenhoop/volume-inventory.json \
    && chmod 0444 /opt/goldenhoop/inventory.json /opt/goldenhoop/rootfs-inventory.json /opt/goldenhoop/volume-inventory.json
ENV LANG=C.UTF-8
ENTRYPOINT ["/usr/local/bin/goldenhoop-image-builder"]
CMD ["prepare"]

# Keep the default build target compatible with the existing container backend.
FROM agent-base AS agent
