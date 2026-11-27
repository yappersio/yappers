# syntax=docker/dockerfile:1
# hub-mailbox from this workspace, built with the repository's pinned toolchain.
FROM rust:1.91-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p hub-mailbox

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
RUN groupadd --system --gid 10001 yappers \
 && useradd --system --uid 10001 --gid yappers \
      --home-dir /var/lib/hub-mailbox --shell /usr/sbin/nologin yappers \
 && install -d -m 0700 -o yappers -g yappers /var/lib/hub-mailbox
COPY --from=build /src/target/release/hub-mailbox /usr/local/bin/hub-mailbox
COPY deploy/docker/mailbox-entrypoint.sh /usr/local/bin/mailbox-entrypoint.sh
RUN chmod 0755 /usr/local/bin/hub-mailbox /usr/local/bin/mailbox-entrypoint.sh

USER 10001:10001
EXPOSE 7843/udp
ENTRYPOINT ["/usr/local/bin/mailbox-entrypoint.sh"]
