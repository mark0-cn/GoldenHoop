FROM rust:1.100.1-bookworm@sha256:49b7b30d7c9511319995d1d5f6ad7a1859588064d6d8cb67dac487c548d71d86 AS build
ENV CARGO_BUILD_JOBS=2
WORKDIR /src
COPY rust-toolchain.toml ./
RUN rustup component add clippy rustfmt
COPY Cargo.toml Cargo.lock rustfmt.toml ./
COPY crates ./crates
COPY spec/domain.openapi.json ./spec/domain.openapi.json
ARG VALIDATE_WORKSPACE=1
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,id=goldenhoop-rust-target,target=/src/target \
    find crates -type f -exec touch {} + \
    && if [ "$VALIDATE_WORKSPACE" = "1" ]; then \
         cargo fmt --all --check \
         && cargo clippy --locked --workspace --all-targets -- -D warnings \
         && cargo test --locked --workspace -- --test-threads=2; \
       elif [ "$VALIDATE_WORKSPACE" != "0" ]; then exit 64; fi \
    && cargo build --locked --release -p goldenhoop-images \
    && cp target/release/goldenhoop-images /goldenhoop-images

# Trusted host service only. The administrator supplies its local daemon socket
# and private state. No socket or host path is ever given to a source workload.
FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
LABEL dev.goldenhoop.image-host="source-export-v1"
COPY --from=build /goldenhoop-images /usr/local/bin/goldenhoop-images
ENTRYPOINT ["/usr/local/bin/goldenhoop-images"]
