# syntax=docker/dockerfile:1
# The image of `kynes serve`, built as docs/technical-designs/architecture.yml's
# distribution describes: a Node stage builds the web interface, a Rust stage
# builds the binary with it embedded, and a distroless stage runs it as a user
# that is not root, with its state in /data. `task build:image` builds it.

# The web interface is plain static files, so build it once on the build platform.
FROM --platform=$BUILDPLATFORM node:26-slim@sha256:d1bc497dd8ceb2b022365a924f667bca16d1cfe64079911ede70f426a8346818 AS ui
WORKDIR /ui
COPY ui/package.json ui/pnpm-lock.yaml ui/pnpm-workspace.yaml ./
# Node.js 25+ ships without corepack. Install the pnpm that package.json pins.
RUN npm install -g "$(node -p 'require("./package.json").packageManager.split("+")[0]')"
RUN --mount=type=cache,target=/root/.local/share/pnpm/store pnpm install --frozen-lockfile
COPY ui ./
RUN pnpm build

FROM rust:1.100-slim-bookworm@sha256:e7e97f5b70b6b2ddad4aa07a235d2cf56863618ea254483aebf9e93fbac6f3bc AS build
ARG TARGETARCH
# How many jobs cargo runs; `task build:image` passes CARGO_BUILD_JOBS through.
ARG CARGO_BUILD_JOBS=default
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
# The configuration schemas and the agent skill are compiled into the binary.
COPY docs/specifications ./docs/specifications
COPY skills ./skills
# Embedded into the release binary.
COPY --from=ui /ui/dist ./ui/dist
RUN --mount=type=cache,id=kynes-cargo-registry-${TARGETARCH},target=/usr/local/cargo/registry \
    --mount=type=cache,id=kynes-cargo-target-${TARGETARCH},target=/src/target \
    cargo build --release --locked --bin kynes && cp target/release/kynes /kynes
# Copy the state directory as a child so Docker preserves its mode.
RUN mkdir /state && mkdir -m 0700 /state/data

# The stand-in OpenID Connect provider, for the local stack in tests/stack only.
# It is never part of the published image: build it with `--target stand-in`.
FROM build AS stand-in-build
COPY examples/oidc-stand-in.rs ./examples/oidc-stand-in.rs
COPY tests/support/oidc.rs ./tests/support/oidc.rs
RUN --mount=type=cache,id=kynes-cargo-registry-${TARGETARCH},target=/usr/local/cargo/registry \
    --mount=type=cache,id=kynes-cargo-target-${TARGETARCH},target=/src/target \
    cargo build --release --locked --example oidc-stand-in && cp target/release/examples/oidc-stand-in /oidc-stand-in

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f AS stand-in
COPY --from=stand-in-build /oidc-stand-in /usr/local/bin/oidc-stand-in
USER nonroot
ENTRYPOINT ["/usr/local/bin/oidc-stand-in"]

# The published image: the last stage, so a plain build produces it.
# distroless/cc ships glibc and the CA bundle rustls-platform-verifier needs.
FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f AS runtime
COPY --from=build /kynes /usr/local/bin/kynes
# Private and writable by nonroot (65532), including in a fresh named volume.
COPY --from=build --chown=65532:65532 /state/ /
# The container's own defaults. Like every KYNES_ variable they override the
# configuration file; pass -e to change them.
ENV KYNES_STATE_DIR=/data \
    KYNES_LISTEN_ADDRESS=0.0.0.0:8080
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 CMD ["/usr/local/bin/kynes", "health"]
USER nonroot
ENTRYPOINT ["/usr/local/bin/kynes"]
# serve reads /etc/kynes/server.yml when it exists, then the environment.
CMD ["serve"]
