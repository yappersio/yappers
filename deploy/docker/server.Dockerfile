# syntax=docker/dockerfile:1
# yappers-server from this workspace, built with the repository's pinned toolchain. The server
# build has no GUI (hub-desktop without its `gui` feature): no webkit or GTK at build or run time.
#
# The build context excludes .git, so pass the commit the binary reports:
#   docker build --build-arg SOURCE_COMMIT=$(git rev-parse HEAD) -f deploy/docker/server.Dockerfile .
FROM rust:1.91-bookworm AS build
ARG SOURCE_COMMIT
WORKDIR /src
# The context includes bots/: the SDKs are compiled into the binary.
COPY . .
RUN test -n "${SOURCE_COMMIT}" \
        || { echo "pass --build-arg SOURCE_COMMIT=\$(git rev-parse HEAD)" >&2; exit 1; } \
 && printf '%s\n' "${SOURCE_COMMIT}" > .source-commit \
 && cargo build --release --locked -p yappers-server

FROM debian:bookworm-slim
# Bots run as child processes: node for JavaScript bots, python3 for Python bots.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates nodejs python3 \
 && rm -rf /var/lib/apt/lists/*
# The server runs as root inside the container with every capability dropped but SETUID,
# SETGID, CHOWN, DAC_OVERRIDE and KILL (docker-compose.yml, README), so each bot's script runs
# as its own yappers-bot-<n> (uids 10002 to 10033): that user cannot read the key secret, the
# control socket, the accounts or another bot's script and files.
RUN for n in $(seq 1 32); do \
      groupadd --system --gid $((10001 + n)) "yappers-bot-$n" \
      && useradd --system --uid $((10001 + n)) --gid "yappers-bot-$n" \
           --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin "yappers-bot-$n"; \
    done \
 && install -d -m 0711 /var/lib/yappers-server
COPY --from=build /src/target/release/yappers-server /usr/local/bin/yappers-server
RUN chmod 0755 /usr/local/bin/yappers-server

# Config (the control address) and data (each bot's encrypted account and package) are
# separate folders in one volume; the key file comes from a secret, never from the volume.
ENV YAPPERS_SERVER_CONFIG_DIR=/var/lib/yappers-server/config \
    YAPPERS_SERVER_DATA_DIR=/var/lib/yappers-server/data \
    YAPPERS_SERVER_KEY_FILE=/run/secrets/yappers-server-key \
    YAPPERS_SERVER_SCRIPT_USER=yappers-bot
VOLUME ["/var/lib/yappers-server"]
USER 0:0
ENTRYPOINT ["yappers-server"]
CMD ["run"]
