# Run your own Yappers server

One command sets up a relay and a mailbox for Yappers on a small Linux server: the relay carries
your devices' connections when they can't reach each other directly, and the mailbox holds
messages for you while you are offline. Your friends keep reaching you whatever servers they use.

## What you need

- A VPS with Debian 12 or 13, or Ubuntu 22.04 or 24.04, on x86_64 or arm64, with a public IPv4
  address. 1 vCPU and 1 GB of RAM should serve a household or a small community; such a server
  costs a few euros a month at Hetzner, netcup and the like.
- Disk for the mailbox: it keeps queued messages within a budget (`--mailbox-budget`, by default
  40G or a third of the free disk if that is less), and account records and recovery data within
  a quarter of it each; give it about three times the budget. The relay stores nothing.
- Traffic: text costs little. Calls and files between devices that can't connect directly
  pass through the relay, at up to 1 MiB/s per device.
- Optionally a DNS name (`--domain`) with an A record (and AAAA for IPv6) pointing at the
  server. Without one the installer uses a free `sslip.io` name made from the server's IPv4
  address, such as `203-0-113-7.sslip.io`. sslip.io is a public DNS service that answers such
  names with the address in them; a real domain is better for long-term use, because a new
  address means a new name, and every device must then add the new server link.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/yappersio/yappers/main/deploy/selfhost/install.sh \
  | sudo bash -s -- --domain relay.example.org --email you@example.org
```

Leave out `--domain` to use the sslip.io name, and `--email` if you don't want Let's Encrypt
to have a contact address. Other options: `--with-pkarr` (an address lookup server, below),
`--mailbox-budget 20G`, `--ip <public IPv4>` for a server behind NAT, `--dns-suffix nip.io`,
`--yes` to skip the question before it changes anything. `install.sh --help` lists them.

The installer checks the system, that the name points at this server and that the ports are
free; downloads `iroh-relay`, `hub-mailbox` and, with `--with-pkarr`, `iroh-dns-server` from
this repository's latest release (or `--version`), each checked against its `SHA256SUMS`, and
keeps the release before for the mailbox to fall back to; gets a Let's Encrypt
certificate and keeps it renewed; writes the configuration to `/etc/yappers` and hardened
systemd services (`yappers-relay`, `yappers-mailbox`, `yappers-pkarr`); and checks that they
answer. At the end it prints the relay URL, the mailbox route and one **server link**:

```text
yappers-server:eyJ2IjoxLCJyZWxheXMiOlsi...
```

In Yappers, open **Settings > Relays > Add your server**, paste the link, press **Test**, then
**Use this server**: the device uses your relay and your mailbox from then on. Do it on each
device. Run `sudo yappers-server link` to show it again with a terminal QR code. This rebuilds
the link from the saved server settings and the live `/var/lib/yappers-mailbox/mailbox-client.json`
route every time, and refreshes `/etc/yappers/server-link.txt`. The installer installs
`qrencode` with the other packages; if it is missing, the command prints the text link alone.

## Manage the server

The installer adds the Bash CLI `/usr/local/bin/yappers-server`. Run `sudo yappers-server`
for a numbered menu (Show link, Status, Upgrade, Reinstall, Logs, Uninstall, Quit), or use:

```bash
sudo yappers-server link
sudo yappers-server status
sudo yappers-server upgrade
sudo yappers-server reinstall
sudo yappers-server logs                 # relay, mailbox and enabled pkarr
sudo yappers-server logs mailbox         # or relay / pkarr
sudo yappers-server uninstall            # keep data
sudo yappers-server uninstall --purge    # type the server name before data is deleted
yappers-server help
```

`status` checks the relay's `/healthz`, the mailbox's `/health/ready`, and, when enabled,
pkarr's `/healthcheck`; shows systemd unit states, the served certificate's expiry date,
free disk space and queue budget use from the mailbox's metrics. It exits nonzero when a
health check or diagnostic is unavailable. Server commands require root (including `link`
and `status`, which read protected service data); help and the menu itself do not.
Without arguments and without a terminal on stdin, the CLI prints help.

## What it opens

| Port | Protocol | Service |
|---|---|---|
| 80 | TCP | relay: captive-portal checks, and Let's Encrypt |
| 443 | TCP | relay: HTTPS and WebSocket traffic |
| 7842 | UDP | relay: QUIC address discovery, so devices learn their public address |
| 7843 | UDP | mailbox: direct connections |
| 8443 | TCP | pkarr server, only with `--with-pkarr` |

An nftables table (`inet yappers`, loaded by `yappers-firewall.service`) limits new connections
per address on these ports: 30 a second (burst 60) on the web ports, 50 (100) on 7842, 20 (40)
on 7843. It changes nothing else; SSH and every other port stay as they were. With ufw or
firewalld active, the installer allows the ports there too. Open them in your provider's
firewall as well. Metrics and health stay on loopback (relay 9090, mailbox 9464, pkarr 9117).

`--with-pkarr` adds `iroh-dns-server` for pkarr address records on TCP 8443, with its own rate
limit on writes per address. A device that adds your server link publishes its address record
there and looks peers up there too, beside Yappers' own pkarr server; short codes stay on Yappers'
own, which everyone redeeming one knows. With it, certbot gets the certificate (the pkarr
server needs it as files) and stops the relay for a few seconds when it renews, every two
months; without it, the relay gets and renews its certificate itself when you give `--email`.

## Upgrade

Run `sudo yappers-server upgrade`, the same install command again, or `sudo bash install.sh`
without options: it keeps the options of
the last run (`/etc/yappers/selfhost.conf`), installs the latest release, and restarts only what
changed. `endpoint.key`, the stores and your edits to `/etc/yappers/hub-mailbox.toml` stay;
`--mailbox-budget` changes only its three byte budgets. A mailbox release that can't open the
previous store (there are no store migrations before v1) is not switched to: the mailbox keeps
running on the old release, and the installer tells you to move `mailbox.redb` aside (keeping
`endpoint.key` and `service.mode`) if you want the upgrade; queued messages are lost then,
devices register again by themselves, and senders resend what they still hold. The installer
never deletes data itself; of the binaries in `/opt/yappers/releases` it keeps the running
release and the one before.

`sudo yappers-server reinstall` re-runs the locally saved installer with `--version` set to
the release selected by `/opt/yappers/current`. Upgrade downloads the current installer and
selects the latest release. Both use `/etc/yappers/selfhost.conf` for the saved options and
keep the installer's confirmation prompt. Local installer and uninstaller copies live in
`/usr/local/lib/yappers-selfhost`.

## Back up

`/var/lib/yappers-mailbox/endpoint.key` is the mailbox's identity: every device and friend
reaches your mailbox by it. Keep a copy somewhere safe. Restoring it, with `mailbox.redb` and
`service.mode` if you have them, into a new server's `/var/lib/yappers-mailbox` before running
the installer brings the same mailbox back. Without it, a new mailbox means adding the new
server link on every device.

## What you can and cannot see

Everything between devices is encrypted end to end. The relay sees which endpoints connect,
from which addresses, when, and how much they send, never the content. The mailbox holds
encrypted messages until their recipients have them or they expire, and one signed record per
account it serves (the route friends reach it by); it sees which endpoints, accounts and
addresses submit and fetch, when, and how much, never the content. The pkarr server holds
signed address records, which are public by design.

## Remove

```bash
sudo yappers-server uninstall            # stop and remove the services; keep the data
sudo yappers-server uninstall --purge    # also delete data after typing the server's name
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
on UDP 7843. It needs `install.sh`, `time-sync.sh`, `uninstall.sh` and `yappers-server` beside it,
so copy the whole `deploy/selfhost` folder to the server:

```bash
# A relay node (relay + pkarr) built from crates.io, the host locked down:
sudo bash relay-node.sh --domain us-1.relay.yappers.io --email ops@yappers.io --binaries build --harden
# With the mailbox, built from a source archive:
sudo bash relay-node.sh --domain eu-2.relay.yappers.io --email ops@yappers.io --with-mailbox \
  --binaries build:/root/hub-src-<commit>.tar.gz     # or build:<git-ref>, dir:<folder>, release
```

Project nodes are named `<region>-<n>.relay.yappers.io` (`eu-1`, `us-1`, `us-2`, `ap-1`); the
script refuses another name under yappers.io. `--alias NAME` adds a name to the same
certificate and nginx site. The script never changes DNS: it checks that every A/AAAA record
of each name points at this server before asking Let's Encrypt, and prints the records to add
when one is missing.

Step by step: checks the system, DNS and ports (only its own units may hold them); asks once;
installs the packages (nginx without its default site, which would take port 80); creates the
`iroh-relay`, `iroh-dns` and `hub-mailbox` users; gets the binaries; installs this folder to
`/usr/local/lib/yappers-selfhost` and the `yappers-server` CLI; sets up time sync; writes
`/etc/iroh-relay/config.toml`, `/etc/iroh-dns-server/config.toml`, the nginx limits and site,
the certbot hooks (`/etc/letsencrypt/renewal-hooks/{pre,post,deploy}`), the units
`iroh-relay`, `iroh-dns-server` and `hub-mailbox` (with the drop-in `policy.conf` and a new
`/etc/hub-mailbox/policy.toml` from the example, budgets sized to the disk); loads the
firewall table (as above); gets the certificate; starts everything; and runs a health check:
the relay's `/healthz` and `/generate_204`, a pkarr GET through nginx (404 for an unknown key),
iroh-dns-server's `/healthcheck`, the listening ports, `timedatectl` NTP sync, the certificate's
expiry, and the mailbox's `/health/ready` and metrics. It ends with the relay URL and pkarr URL
for `BUNDLED_RELAY_URLS` and `BUNDLED_PKARR_RELAY_URLS`, and the mailbox route.

Binaries: `release` downloads them from this repository's release, checked against
`SHA256SUMS`. `dir:<folder>` takes ready binaries from a folder. `build` builds the relay and
pkarr server on the server from crates.io, with no Yappers source: rustup into `/root/.cargo`
(Rust 1.91.0) and `cargo install --locked` of `iroh-relay` (feature `server`) and
`iroh-dns-server` at 1.3.0 (`IROH_SERVERS_VERSION`). `build:<tarball>` (a `git archive` of the
repository) or `build:<git-ref>` (cloned from `--source-repo`) also builds `hub-mailbox` from that
source with `cargo build --release --locked -p hub-mailbox`, with the source's
`rust-toolchain.toml`; a source whose `Cargo.lock` has another `iroh-relay` is refused, and
`--with-mailbox` needs one of these two. Builds live in `/root/yappers-build`.

Every VPS: each binary must be built for this host's CPU (x86_64 or aarch64, read from its ELF
header), else the script stops and names both. A build runs one cargo job per 2 GiB of memory
with swap, and when memory with swap is under 6 GiB it adds a swap file (`/swapfile-yappers`,
also in `/etc/fstab`) if the disk has room; the question before anything changes lists both.

`--harden` (off by default; saved, `--no-harden` stops managing it and undoes nothing) also
locks the host down. When root has a key in `/root/.ssh/authorized_keys`, SSH takes keys only
(`/etc/ssh/sshd_config.d/10-yappers-harden.conf`, checked with `sshd -t` first). It also loads
a default-drop base firewall into `/etc/nftables.conf`, checked with `nft -c` first: established
traffic, loopback, ICMP, SSH on sshd's port (30 new connections a minute per source) and the
node's ports, with forwarding and output left open. With ufw or firewalld active it leaves the
firewall to them. It prints how to undo both. Keep your SSH session open and test a new login
before closing it.

A re-run (or `sudo yappers-server upgrade [relay-node.sh options]`) upgrades in place with the
saved options (`/etc/yappers/relay-node.conf`): each changed config is kept as
`<file>.bak-<stamp>` (not the certbot hooks, which certbot would run), each replaced binary as
`<binary>.prev-<stamp>`, and only changed services restart. Nothing in `/var/lib` is deleted;
a mailbox binary that refuses the store is swapped back. `yappers-server status`, `logs` and
`link` work on a node; `uninstall` does not (stop the units by hand).

## Maintainers

Every release of this repository carries the three server binaries for Linux x86_64 and aarch64,
built by `.github/workflows/release.yml` on Ubuntu 22.04 (glibc 2.35) runners:
`hub-mailbox-linux-<arch>` from the tagged source, and `iroh-relay-linux-<arch>` and
`iroh-dns-server-linux-<arch>` with `cargo install --locked` at `IROH_SERVERS_VERSION`, the one
place their version is pinned. The workflow refuses a value other than the app's `iroh-relay`
in `Cargo.lock`, so a new iroh brings its relay along. Each binary has a `.sha256` file;
`hub-mailbox.service` (`deploy/systemd/hub-mailbox.service`), `hub-mailbox.example.toml`
(`deploy/hub-mailbox/config.example.toml`) and `SHA256SUMS` over every file but `latest.json`
go with them. The installer fetches everything from one release and checks it against that
`SHA256SUMS`.

Run the Bash helper harness without root or network access:

```bash
bash deploy/selfhost/test-helpers.sh
for file in deploy/selfhost/*.sh deploy/selfhost/yappers-server; do bash -n "$file"; done
```


Server time is synchronized with time.cloudflare.com, time.google.com, time.windows.com and pool.ntp.org together.
The installer keeps an existing managed chrony service, otherwise installs systemd-timesyncd. A ten-minute
`yappers-time-sync.timer` forces fresh measurements and records the selected source and offset in the journal;
no answering source produces a warning. Inspect with `journalctl -u yappers-time-sync.service`.
The mailbox answers millisecond UTC only when the Linux kernel reports NTP synchronization; otherwise it answers Unknown.

The coordinator can apply exactly the same setup to an existing server with the standalone script:
`sudo bash deploy/selfhost/time-sync.sh install`. To request a resync and source/offset diagnostic once,
run `sudo /usr/local/lib/yappers-selfhost/time-sync.sh resync`. These commands change the server's time service;
creating this script does not deploy or run them.

Uninstall removes the Yappers resync timer/service and leaves the system NTP service and its public-source configuration enabled. The mailbox unit permits the read-only kernel status probe while keeping an unprivileged user and empty capabilities; install the updated mailbox unit on an existing VPS as part of its normal service deployment.
