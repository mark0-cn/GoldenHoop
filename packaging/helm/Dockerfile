# The context is the verified, extracted Kubernetes release bundle.
FROM ubuntu:24.04@sha256:168a88cc61bdd95c8f871e3903d4e0a525e340c2b28a70dadd6d1503ecc7c391
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --chmod=0555 bin/goldenhoopd bin/goldenhoop /usr/local/bin/
RUN goldenhoopd --version && goldenhoop --version
USER 65532:65532
STOPSIGNAL SIGINT
ENTRYPOINT ["goldenhoopd"]
