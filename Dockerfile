# syntax=docker/dockerfile:1
# rigd and rig in a container, for a server (docs/SELF-HOSTING.md).
#
#   docker build -t open-bitrig .
#
# Agents run INSIDE this container, as its `rig` user: they have what is in
# this image and in /data, and nothing else of the server. Put the tools your
# projects need in an image of your own that starts `FROM` this one.

FROM node:24-bookworm-slim AS ui
WORKDIR /src/app
COPY app/package.json app/package-lock.json ./
RUN npm ci
COPY app/ ./
RUN npm run build

# Debian 12, so that the programs also run on the servers of the last years
# (glibc 2.36), which the CI uses to test `rig hub install` with them.
FROM rust:1-bookworm AS programs
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY .cargo/ .cargo/
COPY crates/ crates/
COPY scripts/install.sh scripts/install.sh
# Compiled into rig: the templates of `rig new`, and the skills.
COPY examples/ examples/
COPY skills/ skills/
COPY --from=ui /src/app/dist /ui
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    RIG_EMBED_UI=/ui cargo build --release --locked --bin rigd --bin rig \
    && install -D -t /out target/release/rigd target/release/rig

FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        bash ca-certificates curl git less openssh-client procps tini \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --user-group --home-dir /data --no-create-home --shell /bin/bash rig \
    && install -d -m 0700 -o rig -g rig /data
COPY --from=programs /out/ /usr/local/bin/
COPY deploy/entrypoint.sh /usr/local/bin/rig-entrypoint
COPY LICENSE-MIT LICENSE-APACHE /usr/share/doc/open-bitrig/
# Agents' own installers put them in ~/.local/bin, which is in /data and so
# survives a new image.
ENV HOME=/data RIG_HOME=/data/.rig SHELL=/bin/bash LANG=C.UTF-8 \
    PATH=/data/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
USER rig
WORKDIR /data
VOLUME /data
# 7421: members' machines (TLS). 7422: people, plain HTTP, only for a reverse
# proxy. rigd's own port, 7420, is not reachable from outside the container.
EXPOSE 7421 7422
HEALTHCHECK --interval=30s --timeout=10s --start-period=20s --start-interval=2s \
    CMD ["rig", "status"]
# tini ends what agents leave behind.
ENTRYPOINT ["tini", "--", "rig-entrypoint"]
CMD ["rigd"]
LABEL org.opencontainers.image.source="https://github.com/ManzoliW/open-bitrig" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"
