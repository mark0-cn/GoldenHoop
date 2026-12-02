FROM rust:1-bookworm@sha256:ade39a710ef85f3506cffcfec3e8a24ba090badef1dff2fb798f71d878833fea AS build
COPY crates/kubernetes/src/bin/runtime_guard.rs /src/runtime_guard.rs
RUN rustc --edition 2024 -C opt-level=2 -C target-feature=+crt-static -C strip=symbols \
    /src/runtime_guard.rs -o /goldenhoop-kube-guard

FROM scratch
COPY --from=build /goldenhoop-kube-guard /goldenhoop-kube-guard
USER 65532:65532
ENTRYPOINT ["/goldenhoop-kube-guard"]
