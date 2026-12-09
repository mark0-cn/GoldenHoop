# The accepted host programs target glibc 2.38+. Keep the shipped programs
# byte-for-byte; there is deliberately no Rust build in this image.
FROM ubuntu:26.04@sha256:a8417def3fc37c2d8cf513fe69ef871d415a45a27847779fae461c5047710edd AS base
# The minimal Ubuntu filesystem has no CA store. Rust's HTTP client needs
# a trust store at initialization, even for the private loopback transport.
FROM alpine:3.25@sha256:69447917796609cfd4bc55d0e4989e311549510ca3c5ee4eb768e25dce5f78bc AS trust
FROM base AS unpack
ARG HOST_ARCHIVE_SHA256
COPY host.tar.gz /tmp/host.tar.gz
RUN printf '%s  /tmp/host.tar.gz\n' "$HOST_ARCHIVE_SHA256" | sha256sum --strict --check \
    && mkdir /package && tar -xzf /tmp/host.tar.gz -C /package \
    && cd /package && sha256sum --strict --check SHA256SUMS

FROM base
ARG HOST_ARCHIVE_SHA256
ARG AGENT_CONFIG_ID
ARG RELEASE_VERSION
ARG COMPOSE_SHA256
LABEL org.opencontainers.image.title="GoldenHoop server" \
      org.opencontainers.image.source="https://github.com/mark0-cn/GoldenHoop" \
      org.opencontainers.image.version="$RELEASE_VERSION" \
      dev.goldenhoop.host-archive-sha256="$HOST_ARCHIVE_SHA256" \
      dev.goldenhoop.compose-sha256="$COMPOSE_SHA256" \
      dev.goldenhoop.agent-config-id="$AGENT_CONFIG_ID"
ENV GOLDENHOOP_AGENT_IMAGE=$AGENT_CONFIG_ID
COPY --from=trust /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=unpack /package/bin/ /usr/local/bin/
COPY --from=unpack /package/LICENSE /package/SOURCE_REVISION /usr/share/doc/goldenhoop/
RUN goldenhoopd --version && goldenhoop --version \
    && install -d -m 0700 -o 65532 -g 65532 /var/lib/goldenhoop /var/lib/goldenhoop-artifacts
USER 65532:65532
STOPSIGNAL SIGINT
ENTRYPOINT ["goldenhoopd"]
CMD ["--help"]
