# syntax=docker/dockerfile:1
# yappers-server from the Yappers release, verified with the release's Ed25519 signature (the
# check deploy/server/install.sh makes). The server build has no GUI: no webkit or GTK. No
# source is needed. Build with the context deploy/docker and --build-arg VERSION=<release tag>.
# The base is pinned by digest (debian:stable-slim's multi-arch index, looked up 2026-12-03);
# move it with --build-arg DEBIAN_IMAGE=debian:stable-slim@sha256:<digest> after a review.
ARG DEBIAN_IMAGE=debian:stable-slim@sha256:a64d9dbf633e2a2503afac76be521dc25d9b5765150b30d31a3914d4ae969cab

FROM ${DEBIAN_IMAGE} AS fetch
ARG TARGETARCH
ARG VERSION
ARG RELEASES_REPO
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl openssl \
 && rm -rf /var/lib/apt/lists/*
COPY fetch-release.sh /usr/local/bin/fetch-release.sh
RUN fetch-release.sh signed /out/yappers-server

FROM ${DEBIAN_IMAGE}
ARG VERSION
LABEL org.opencontainers.image.title="yappers-server" \
      org.opencontainers.image.version="${VERSION}"
# Bots run as child processes: node for JavaScript bots, python3 for Python bots.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates nodejs python3 \
 && rm -rf /var/lib/apt/lists/*
# The server runs as root inside the container with every capability dropped but SETUID,
# SETGID, CHOWN and KILL (docker-compose.yml, README), so each bot's script runs
# as its own yappers-bot-<n> (uids 10002 to 10033): that user cannot read the key secret, the
# control socket, the accounts or another bot's script and files.
RUN for n in $(seq 1 32); do \
      groupadd --system --gid $((10001 + n)) "yappers-bot-$n" \
      && useradd --system --uid $((10001 + n)) --gid "yappers-bot-$n" \
           --no-create-home --home-dir /nonexistent --shell /usr/sbin/nologin "yappers-bot-$n"; \
    done \
 && install -d -m 0711 /var/lib/yappers-server
COPY --from=fetch /out/yappers-server /usr/local/bin/yappers-server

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
