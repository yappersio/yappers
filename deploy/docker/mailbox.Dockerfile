# syntax=docker/dockerfile:1
# hub-mailbox from the Yappers release, verified against the release's SHA256SUMS. No source
# is needed. Build with the context deploy/docker and --build-arg VERSION=<release tag>.
# Pin the base for releases: --build-arg DEBIAN_IMAGE=debian:stable-slim@sha256:<digest>
ARG DEBIAN_IMAGE=debian:stable-slim

FROM ${DEBIAN_IMAGE} AS fetch
ARG TARGETARCH
ARG VERSION
ARG RELEASES_REPO
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*
COPY fetch-release.sh /usr/local/bin/fetch-release.sh
RUN fetch-release.sh sums hub-mailbox /out/hub-mailbox

FROM ${DEBIAN_IMAGE}
ARG VERSION
LABEL org.opencontainers.image.title="yappers-mailbox" \
      org.opencontainers.image.version="${VERSION}"
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
RUN groupadd --system --gid 10001 yappers \
 && useradd --system --uid 10001 --gid yappers \
      --home-dir /var/lib/hub-mailbox --shell /usr/sbin/nologin yappers \
 && install -d -m 0700 -o yappers -g yappers /var/lib/hub-mailbox
COPY --from=fetch /out/hub-mailbox /usr/local/bin/hub-mailbox
COPY mailbox-entrypoint.sh /usr/local/bin/mailbox-entrypoint.sh
RUN chmod 0755 /usr/local/bin/mailbox-entrypoint.sh

USER 10001:10001
EXPOSE 7843/udp
ENTRYPOINT ["/usr/local/bin/mailbox-entrypoint.sh"]
