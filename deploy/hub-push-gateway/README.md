# Push gateway beside a mailbox

Build `hub-push-gateway` from the same checkout as the mailbox. On the host:

```sh
sudo install -d -m 0700 /root/yappers-push
sudo /opt/yappers/current/hub-push-gateway keygen --out /root/yappers-push/hpke.key
sudo install -d -m 0755 /etc/hub-push-gateway
sudo install -m 0644 deploy/hub-push-gateway/config.example.toml /etc/hub-push-gateway/config.toml
```

Keep that file, the APNs `.p8` and the FCM service-account JSON outside the repository,
owned by root with mode `0600` or `0400`. Never put private keys in the TOML file.

In `/etc/hub-push-gateway/config.toml`, fill the public provider identifiers and
remove any unused provider section. Install locally:

```sh
sudo bash deploy/hub-push-gateway/install.sh \
  --binary /opt/yappers/current/hub-push-gateway \
  --config /etc/hub-push-gateway/config.toml \
  --hpke-key /root/yappers-push/hpke.key \
  --apns-key /root/yappers-push/apns.p8 \
  --fcm-account /root/yappers-push/fcm.json
```

The installer validates ownership and permissions, creates the service account and
loads private copies with systemd `LoadCredential`. Secret file paths are configurable;
the template names the service's credential copies. Omit the flag for an unused provider.
Use `systemctl is-active hub-push-gateway` to check startup. The loopback listener is
`127.0.0.1:8450`; set the co-located mailbox's `HUB_MAILBOX_PUSH_GATEWAY` to
`http://127.0.0.1:8450` in a systemd override. Neither installer changes wake policy.

Before a phone can register, the coordinator must pin the deployed gateway's public
HPKE key and key id in `crates/hub-net/src/push.rs`. Provisioning and real provider
delivery checks happen on the host; this repository work does not deploy anything.

## The official gateway (eu-1, since 2026-11-02)

- eu-1's nginx TLS server on 8443 routes `location = /v1/wake` and
  `location = /v1/introduce` to `127.0.0.1:8450`, with its own per-IP limit
  (`/etc/nginx/conf.d/yappers-push-limits.conf`). Every other path still goes to pkarr.
- eu-1's mailbox calls `http://127.0.0.1:8450/`. Every other mailbox, self-hosted ones
  included, defaults to `https://eu-1.relay.yappers.io:8443/` (`OFFICIAL_PUSH_GATEWAY` in
  `apps/hub-mailbox/src/cli.rs`). us-1 sets it in the `zz-push.conf` drop-in.
- The gateway's `[mailboxes]` table pins the eu-1 and us-1 mailbox endpoint ids. Every
  other mailbox store introduces itself with its signed service description
  (`POST /v1/introduce`: the Describe answer's descriptor and introduction, in an
  envelope its endpoint key signs with a fresh issue time) and is then served on a
  per-store budget: one full batch and one wake a second at first, growing with the
  wakes the providers accept for it, falling to a floor when most of its wakes fail. A
  live introduction never moves to another store and its expiry never moves earlier.
  Unproven stores also share one ingress of 50 wakes a second (burst 128); pinned and
  proven stores never draw from it. Proven stores and their introductions live in their
  own table tier, so a flood of new stores can only evict other newcomers. An endpoint without a live introduction gets `401` before any registration is
  opened; the mailbox introduces itself and retries. `{ block = true }` refuses one.
- eu-1 was not set up by `relay-node.sh`, so re-running that script there would rewrite
  the nginx site and drop the `/v1/wake` location. Add the location back afterwards.

### In-flight work

Admission caps accepted wakes at 256 globally, 64 per signed mailbox source,
and 128 for each provider (both APNs environments share that provider limit).
A full admission pool returns the existing HTTP 429 busy response with
Retry-After; it does not consume the batch nonce or recipient budget. Permits
stay with actual jobs through completion, timeout, or cancellation. Each wake
has one ten-second deadline including OAuth and any credential retry.

FCM shares one four-second OAuth renewal across waiters. A failed renewal is
cached for five seconds; rejecting an old token cannot invalidate a newer one.
Store budgets count wakes rather than batches. A device token past its spacing or
hourly budget gets `RETRY` for that wake, so the mailbox sends it again shortly; a wake
is coalesced, never dropped. The token, store, introduction and replay tables are
bounded and evict instead of refusing. Old or unknown `[limits]` keys (the retired
`unknown_mailbox*` ones included) are logged as warnings at startup and ignored.
