# Run your own Yappers server

To keep mailbox allocations private, add `--allow-account <account ID>` to the installer command.
Repeat it for each account. Find your ID in Settings > Mailbox > Advanced. Friends still deliver
with their grants without signing up here. With no list, signup is open (`--mode public`); a list
means `--mode private`, which the installer passes to the mailbox (the mailbox refuses a list
without it) and saves with the list. If a saved private mailbox ever has no accounts left, the
installer stops instead of starting it public; `--mode public` opens it on purpose. Upgrades
preserve the saved list; passing the option again replaces it. Restart the service after
changing its list; removed accounts cannot use their allocation.

After account setup, open **Settings > Mailbox > Advanced** on your main device.
Choose **My server**, or the recommended **My server + one Yappers mailbox**, and
paste the installer’s server link. Run **Check mailbox**, review the consequences,
then type the confirmation phrase. Open Yappers on any pending devices. The final
verification respects the one-check-per-minute limit before friends are updated.
Choosing **Yappers mailboxes** uses the same check and confirmation flow to return.

One command sets up a relay and a mailbox for Yappers on a small Linux server: the relay carries
your devices' connections when they can't reach each other directly, and the mailbox holds
messages for you while you are offline. Your friends keep reaching you whatever servers they use.
To run the same services with Docker instead, see the
[Docker quick start](../docker/README.md).

## What you need

- A VPS with Debian 12 or 13, or Ubuntu 22.04 or 24.04, on x86_64 or arm64, with a public IPv4
  address. 1 vCPU and 1 GB of RAM should serve a household or a small community; such a server
  costs a few euros a month at Hetzner, netcup and the like.
- At least 8 GiB of free disk for the mailbox's fixed capacity reserve, plus room for its
  databases and operating system. Protected record/control growth refuses below that reserve, even if startup succeeds.
  The relay stores nothing.
- Traffic: text costs little. Calls and files between devices that cannot connect directly
  pass through the relay. The configured limit is 2 MiB/s received from each client connection,
  with an 8 MiB burst; it does not cap the server's total egress. For that reason the relay
  accepts only the endpoints you list (see "Who may use the relay"); a public relay is opt-in.
- A DNS name (`--domain`) with an A record (and AAAA for IPv6) pointing at the server. Without
  one the installer stops: a name made from the IPv4 address (`203-0-113-7.sslip.io`) would go
  into your server link and the mailbox's signed descriptor, so every contact, and anyone who
  asks your mailbox, would learn this server's IP address. If you accept that, say so with
  `--dns-suffix sslip.io` (or `nip.io`); the installer then warns on every run. A real domain
  hides the address and survives an address change.

## Install

```bash
v=v0.0.2 # the published release tag to install
b=https://github.com/yappersio/yappers-releases/releases/download/$v
curl --proto '=https' --tlsv1.2 -fsSL -O "$b/selfhost-install.sh" -O "$b/SHA256SUMS" \
  && grep -E ' \*?selfhost-install\.sh$' SHA256SUMS | sha256sum -c - \
  && sudo bash selfhost-install.sh --version "$v" --domain relay.example.org --email you@example.org
```

The downloads come from the public releases repository `yappersio/yappers-releases` (the
source repository stays private until the beta ends); the installer is the only file you run
before its checksum is checked, and it checks every binary it fetches the same way. The
one-liner stops at the first failed step, so a bad checksum runs nothing.

Mailbox signup: by default anyone may sign up for a mailbox allocation (`--mode public`). Add
`--mode private --allow-account <account ID>` (repeat the account option for each account) to
restrict allocations to those accounts; friends still deliver with their grants. `--mode
private` without an account ID is refused, and `--mode public` clears a saved list.

Leave out `--email` if you don't want Let's Encrypt to have a contact address. Other options: `--with-pkarr` (an address lookup server, below),
`--ip <public IPv4>` for a server behind NAT, `--dns-suffix nip.io`,
`--yes` to skip the question before it changes anything. `install.sh --help` lists them.

The installer checks the system, that the name points at this server and that the ports are
free; downloads `iroh-relay`, `hub-mailbox` and, with `--with-pkarr`, `iroh-dns-server` from
the releases repository's latest release (or `--version`), each checked against its `SHA256SUMS`, and
keeps the previous release binaries; gets a Let's Encrypt
certificate and keeps it renewed; writes the configuration to `/etc/yappers` and hardened
systemd services (`yappers-relay`, `yappers-mailbox`, `yappers-pkarr`); and checks that they
answer. At the end it prints the relay URL, the mailbox route and one **server link**:

```text
yappers-server:eyJ2IjoxLCJyZWxheXMiOlsi...
```

In Yappers, open **Settings > Relays > Add your server**, paste the link, press **Test**, then
**Use this server**: the device uses your relay and your mailbox from then on. Do it on each
device. Run `sudo yappers-relay link` to show it again with a terminal QR code. This rebuilds
the link from the saved server settings and the live `/var/lib/yappers-mailbox/mailbox-client.json`
catalog source every time, and refreshes `/etc/yappers/server-link.txt`. The installer installs
`qrencode` with the other packages; if it is missing, the command prints the text link alone.

The mailbox accepts `HUB_MAILBOX_PUSH_GATEWAY` or `--push-gateway <https URL>`;
`--no-push` disables wakes explicitly. The coordinator must pin the official default
at `OFFICIAL_PUSH_GATEWAY` in the server CLI; until supplied, startup warns once when push is off.
For a gateway on this host, see [the gateway installer](../hub-push-gateway/README.md).
Delivery custody works without push. Startup emits `mailbox_store_id`, `mailbox_service_key`, `mailbox_endpoint_id`,
`mailbox_catalog_entry` and `mailbox_describe_reply`. The helper copies the existing signed
catalog entry and its pins into the app's configured source JSON.

## Manage the server

The installer adds the Bash CLI `/usr/local/bin/yappers-relay`. Run `sudo yappers-relay`
for a numbered menu (Show link, Status, Upgrade, Reinstall, Logs, Uninstall, Quit), or use:

```bash
sudo yappers-relay link
sudo yappers-relay status
sudo yappers-relay mailbox-catalog       # JSON array for operator/mailbox-catalog.json
sudo yappers-relay upgrade
sudo yappers-relay reinstall
sudo yappers-relay logs                 # relay, mailbox and enabled pkarr
sudo yappers-relay logs mailbox         # or relay / pkarr
sudo yappers-relay uninstall            # keep data
sudo yappers-relay uninstall --purge    # type the server name before data is deleted
yappers-relay help
```

`status` checks the relay's `/healthz`, the current mailbox systemd invocation's completed
startup and catalog output, and, when enabled, pkarr's `/healthcheck`; it shows unit states,
the served certificate's expiry date, free disk space and the mailbox's fixed reserve. It exits nonzero when a
health check or diagnostic is unavailable. Server commands require root (including `link`
and `status`, which read protected service data); help and the menu itself do not.
Without arguments and without a terminal on stdin, the CLI prints help.

## Who may use the relay

`iroh-relay` 1.3.0 has no total egress or connection cap, so the installer's cap is an access
list: the relay lets only the listed endpoints relay (`access.allowlist` in
`/etc/yappers/relay.toml`). The mailbox's own endpoint is added automatically after its first
start; add your devices with `--relay-allow-endpoint <endpoint ID>` (repeatable; the ID is in
Settings > Connections on a device). Strangers cannot then spend your uplink. The cost: friends
cannot reach you *through your relay*; they still reach you directly and through the mailbox.
`--public-relay` opens the relay to everyone (`--private-relay` closes it again): do that only
on a server whose bandwidth you can give away, and consider a host shaper such as `tc` to cap its
total rate. IPv6 sources are limited per /64 by the firewall below; the rules only see *new*
connections, so a flow that is already established (a QUIC call) is not limited by them, and
per-connection limits are the app's and the relay's `rx` limit's job.

## What it opens

| Port | Protocol | Service |
|---|---|---|
| 80 | TCP | relay: captive-portal checks, and Let's Encrypt |
| 443 | TCP | relay: HTTPS and WebSocket traffic |
| 7842 | UDP | relay: QUIC address discovery, so devices learn their public address |
| 7843 | UDP | mailbox: direct connections |
| 8443 | TCP | pkarr server, only with `--with-pkarr` |

An nftables table (`inet yappers`, loaded by `yappers-firewall.service`) limits new connections
per source on these ports (an IPv4 address, or an IPv6 /64): 30 a second (burst 60) on the web ports, 50 (100) on 7842, 20 (40)
on 7843. It changes nothing else; SSH and every other port stay as they were. With ufw or
firewalld active, the installer allows the ports there too. Open them in your provider's
firewall as well. Relay and pkarr metrics stay on loopback (9090 and 9117). The mailbox has no HTTP health or metrics listener.

`--with-pkarr` adds `iroh-dns-server` for pkarr address records on TCP 8443, with its own rate
limit on writes per address. A device that adds your server link publishes its address record
there and looks peers up there too, beside Yappers' own pkarr server; short codes stay on Yappers'
own, which everyone redeeming one knows. With it, certbot gets the certificate (the pkarr
server needs it as files) and stops the relay for a few seconds when it renews, every two
months; without it, the relay gets and renews its certificate itself when you give `--email`.

## Upgrade

Run `sudo yappers-relay upgrade`, the same install command again, or `sudo bash install.sh`
without options: it keeps the options of
the last run (`/etc/yappers/selfhost.conf`), installs the latest release, and restarts only what
changed. The mailbox StoreId in `store.env`, endpoint key, service signing key and databases
stay together in `/var/lib/yappers-mailbox`. A startup refusal leaves these files untouched;
inspect the unit journal before another start. The installer keeps the running and previous
release binaries and never removes queued data.

`sudo yappers-relay reinstall` re-runs the locally saved installer with `--version` set to
the release selected by `/opt/yappers/current`. Upgrade downloads the current installer and
selects the latest release. Both use `/etc/yappers/selfhost.conf` for the saved options and
keep the installer's confirmation prompt. Local installer and uninstaller copies live in
`/usr/local/lib/yappers-selfhost`.

## Back up

Stop the mailbox before backing up its complete `/var/lib/yappers-mailbox` directory. Keep
`store.env`, `endpoint.key`, `service.key`, `mailbox.redb` and `admission.redb` together. The service
key is the pin devices trust; an endpoint key alone cannot restore that service identity. Keep
the private key files protected, and preserve their owner and modes when restoring the directory.

## What you can and cannot see

Everything between devices is encrypted end to end. The relay sees which endpoints connect,
from which addresses, when, and how much they send, never the content. The mailbox holds
encrypted messages until their recipients have them or they expire, and one signed record per
account it serves (the route friends reach it by); it sees which endpoints, accounts and
addresses submit and fetch, when, and how much, never the content. The pkarr server holds
signed address records, which are public by design.

## Remove

```bash
sudo yappers-relay uninstall            # stop and remove the services; keep the data
sudo yappers-relay uninstall --purge    # also delete data after typing the server's name
```

These call the saved `uninstall.sh`. `--yes` skips only the stop-services confirmation; it
never skips typing the server name for `--purge`. A purge also removes the CLI and its helpers.

## sslip.io, nip.io and Let's Encrypt limits

Let's Encrypt limits new certificates per registered domain (50 a week). A name under a domain
on the Public Suffix List counts on its own; neither sslip.io nor nip.io is on it in the copies
we checked (JDK snapshots from 2024), so every user of sslip.io shares one budget, and a busy
week can refuse a new certificate. Renewals are not refused by that limit. If it happens, run
the installer again later, or with `--dns-suffix nip.io` (a separate budget). For heavy or
long-term use, use your own domain.

## A relay node (the project's regional nodes)

`relay-node.sh` sets up a node with the layout of the project's EU node instead of the layout
above: `iroh-relay` on TCP 80/443 and UDP 7842, `iroh-dns-server` (pkarr) on 127.0.0.1:8444
behind nginx on TCP 8443, certbot standalone, time sync and, with `--with-mailbox`, `hub-mailbox`
on UDP 7843. It needs `install.sh`, `time-sync.sh`, `uninstall.sh` and `yappers-relay` beside it,
so copy the whole `deploy/selfhost` folder to the server:

```bash
# A relay node (relay + pkarr) from the release, the host locked down:
sudo bash relay-node.sh --domain us-1.relay.yappers.io --email ops@yappers.io --harden
# With the mailbox, pinned to one release (or dir:<folder> for ready binaries):
sudo bash relay-node.sh --domain eu-2.relay.yappers.io --email ops@yappers.io --with-mailbox \
  --version v0.0.2
```

Project nodes are named `<region>-<n>.relay.yappers.io` (`eu-1`, `us-1`, `us-2`, `ap-1`); the
script refuses another name under yappers.io. `--alias NAME` adds a name to the same
certificate and nginx site. The script never changes DNS: it checks that every A/AAAA record
of each name points at this server before asking Let's Encrypt, and prints the records to add
when one is missing.

Step by step: checks the system, DNS and ports (only its own units may hold them); asks once;
installs the packages (nginx without its default site, which would take port 80); creates the
`iroh-relay`, `iroh-dns` and `hub-mailbox` users; gets the binaries; installs this folder to
`/usr/local/lib/yappers-selfhost` and the `yappers-relay` CLI; sets up time sync; writes
`/etc/iroh-relay/config.toml`, `/etc/iroh-dns-server/config.toml`, the nginx limits and site,
the certbot hooks (`/etc/letsencrypt/renewal-hooks/{pre,post,deploy}`), the units
`iroh-relay`, `iroh-dns-server` and `hub-mailbox` (with its current command flags and stable
StoreId in `/var/lib/hub-mailbox/store.env`); loads the
firewall table (as above); gets the certificate; starts everything; and runs a health check:
the relay's `/healthz` and `/generate_204`, a pkarr GET through nginx (404 for an unknown key),
iroh-dns-server's `/healthcheck`, the listening ports, `timedatectl` NTP sync, the certificate's
expiry, and the mailbox's current invocation startup and catalog output. It ends with the relay URL and pkarr URL
for `BUNDLED_RELAY_URLS` and `BUNDLED_PKARR_RELAY_URLS`, and the mailbox route.

Binaries: `release` (the default) downloads `iroh-relay`, `iroh-dns-server` and, with
`--with-mailbox`, `hub-mailbox` from the public releases repository `yappersio/yappers-releases`
(the latest release, or `--version`), each checked against the release's `SHA256SUMS`.
`dir:<folder>` takes ready binaries from a folder. There is no build on the server and no
source is needed.

Every VPS: each binary must be built for this host's CPU (x86_64 or aarch64, read from its ELF
header), else the script stops and names both.

`--harden` (off by default; saved, `--no-harden` stops managing it and undoes nothing) also
locks the host down. When root has a key in `/root/.ssh/authorized_keys`, SSH takes keys only
(`/etc/ssh/sshd_config.d/10-yappers-harden.conf`, checked with `sshd -t` first). It also loads
a default-drop base firewall into `/etc/nftables.conf`, checked with `nft -c` first: established
traffic, loopback, ICMP, SSH on sshd's port (30 new connections a minute per source) and the
node's ports, with forwarding and output left open. With ufw or firewalld active it leaves the
firewall to them. It prints how to undo both. Keep your SSH session open and test a new login
before closing it.

A re-run (or `sudo yappers-relay upgrade [relay-node.sh options]`) upgrades in place with the
saved options (`/etc/yappers/relay-node.conf`): each changed config is kept as
`<file>.bak-<stamp>` (not the certbot hooks, which certbot would run), each replaced binary as
`<binary>.prev-<stamp>`, and only changed services restart. Nothing in `/var/lib` is deleted;
a mailbox startup refusal leaves its identity and store files untouched. `yappers-relay status`, `logs` and
`link` work on a node; `uninstall` does not (stop the units by hand).

## Maintainers

A server release must carry the Linux binaries for x86_64 and aarch64, named
`hub-mailbox-linux-<arch>`, `iroh-relay-linux-<arch>`, `iroh-dns-server-linux-<arch>`,
`hub-push-gateway-linux-<arch>` and `yappers-server-<arch>-unknown-linux-gnu` (with its `.sig`,
and `VERSION`), plus `hub-mailbox.service` and checksum entries for every server asset.
The release workflow's `server-binaries` job builds them (`iroh-relay` and `iroh-dns-server`
with `cargo install --locked` at `IROH_SERVERS_VERSION`, the rest from the tagged source);
`deploy/release/build-server-binaries.sh` does the same locally on a Linux machine.

Run `bash deploy/selfhost/package-helpers.sh <release-asset-directory>` from the
same source commit. It packages `selfhost-install.sh`, `selfhost-uninstall.sh`,
`selfhost-time-sync.sh`, `selfhost-relay-node.sh`, and `selfhost-yappers-relay`;
it adds/replaces their SHA256SUMS entries while preserving binary entries. The
release workflow attaches this helper set from its checked-out source commit to
the owner-reviewed draft. The `server-binaries` job supplies the binary assets and their entries.

Installation, reinstall and upgrade select one tag and fetch helpers from that
release's assets, verifying the complete set before installation or execution.
Release-mode relay nodes use the same helper assets. Reinstall also verifies
existing binaries instead of trusting an executable bit. Missing helper assets,
missing checksums, or a mismatched digest fail closed: pre-release has no main
fallback, migration or compatibility period. Publish the full asset set before
deploying. Checksums bind the files to the trusted release origin; they are not
an independent publisher signature. `dir:` node installs keep the explicitly
operator-supplied local helper tree.

Run the Bash helper harness without root or network access:

```bash
bash deploy/selfhost/test-helpers.sh
for file in deploy/selfhost/*.sh deploy/selfhost/yappers-relay; do bash -n "$file"; done
```


Server time is synchronized with time.cloudflare.com, time.google.com, time.windows.com and pool.ntp.org together.
The installer keeps an existing managed chrony service, otherwise installs systemd-timesyncd. A ten-minute
`yappers-time-sync.timer` forces fresh measurements and records the selected source and offset in the journal;
no answering source produces a warning. Inspect with `journalctl -u yappers-time-sync.service`.
Mailbox signed timestamps require a synchronized host clock; its startup does not expose a time endpoint.

The coordinator can apply exactly the same setup to an existing server with the standalone script:
`sudo bash deploy/selfhost/time-sync.sh install`. To request a resync and source/offset diagnostic once,
run `sudo /usr/local/lib/yappers-selfhost/time-sync.sh resync`. These commands change the server's time service;
creating this script does not deploy or run them.

Uninstall removes the Yappers resync timer/service and leaves the system NTP service and its public-source configuration enabled. The mailbox unit uses an unprivileged user, protected clock and empty capabilities.

## Relay resource limits (iroh-relay 1.3.0)

Both generated relay configurations use `[limits.client.rx]`: at most 2 MiB/s
received from each client connection, with an 8 MiB burst. These are the real
`Limits.client_rx` / `ClientRateLimit` fields in the pinned crate's
`src/server.rs`, mapped from the CLI's `PerClientRateLimitConfig.rx` in `src/main.rs`.
The HTTP/WebSocket accept path wraps each connection in `RateLimited`.

The upstream `accept_conn_limit` and `accept_conn_burst` fields are explicitly
unimplemented and are no longer emitted. Upstream provides no total live-client
or aggregate egress cap in this version. Existing firewall/nginx address-rate
rules and systemd memory/FD limits are separate protections. An operator wanting
a total connection or bandwidth budget must set an appropriate host/proxy policy;
per-address limits also have different fairness effects for NAT and IPv6 addresses.
