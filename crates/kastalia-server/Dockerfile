# syntax=docker/dockerfile:1.29
# ***
#
# Kastalia
#
# SPDX-License-Identifier: Apache-2.0
#
# ***

# The kastalia-server image: one static-ish binary on distroless, as a non-root user, with its
# data on the /data volume. Build from the repository root:
#
#     docker build -f crates/kastalia-server/Dockerfile -t kastalia-server .
#
# The builder runs on the build machine's own architecture and cross-compiles for the target, so
# a multi-arch build needs no emulation. Dependencies build in their own cached layer (cargo-chef).

# === Build === #

# The toolchain, the target's linker and cargo-chef, which change rarely.
FROM --platform=$BUILDPLATFORM rust:1-bookworm AS chef
ARG TARGETARCH
WORKDIR /src
COPY rust-toolchain.toml .
RUN set -eu; \
    case "$TARGETARCH" in \
        amd64) echo "target=x86_64-unknown-linux-gnu" > /target.env ;; \
        arm64) apt-get update && apt-get install -y --no-install-recommends gcc-aarch64-linux-gnu libc6-dev-arm64-cross \
                   && rm -rf /var/lib/apt/lists/*; \
               printf '%s\n' target=aarch64-unknown-linux-gnu \
                   'export CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc' \
                   'export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc' > /target.env ;; \
        *) echo "unsupported architecture $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    . /target.env; \
    rustup target add "$target"; \
    cargo install --locked cargo-chef --version 0.1.78

# The dependency list alone, so the next layer is reused until a manifest or the lock file changes.
FROM chef AS plan
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

# Dependencies build into a layer of their own, which the CI layer cache keeps; only Kastalia's
# own crates rebuild when sources change.
FROM chef AS build
COPY --from=plan /src/recipe.json recipe.json
RUN . /target.env; cargo chef cook --locked --release -p kastalia-server --target "$target" --recipe-path recipe.json
COPY . .
RUN set -eu; \
    . /target.env; \
    cargo build --locked --release -p kastalia-server --target "$target"; \
    cp "target/$target/release/kastalia-server" /kastalia-server; \
    mkdir /data

# === Runtime === #

FROM gcr.io/distroless/cc-debian12:nonroot
LABEL org.opencontainers.image.title="kastalia-server" \
      org.opencontainers.image.description="Kastalia sync server" \
      org.opencontainers.image.source="https://github.com/stokker-technologies/kastalia" \
      org.opencontainers.image.licenses="Apache-2.0"
COPY --from=build /kastalia-server /usr/local/bin/kastalia-server
COPY --from=build --chown=65532:65532 /data /data
ENV KASTALIA_DATA=/data
VOLUME ["/data"]
EXPOSE 8080
USER 65532:65532
HEALTHCHECK --interval=30s --timeout=5s --start-period=20s CMD ["/usr/local/bin/kastalia-server", "health"]
ENTRYPOINT ["/usr/local/bin/kastalia-server"]
CMD ["serve"]
