# Community relays and mailboxes

Yappers shows a community list of relays and mailboxes in Settings > Relays and
Settings > Mailbox. People tick a relay to use it, or choose a mailbox through
the normal mailbox change flow. Yappers' own relays and mailbox stay the default.
The list never removes them and never selects anything for anyone.

The list is one signed file in the public `yappersio/yappers-releases`
repository:

- `community/catalog.json`: the list
- `community/catalog.sig`: its signature

The app fetches both from
`https://raw.githubusercontent.com/yappersio/yappers-releases/main/community/`.
It fetches when a person opens the Relays or Mailbox screen (at most once an
hour), when they press Refresh, and at most once a day in the background. In
privacy mode it never fetches. Latency checks run only when a person presses
Check, and never in privacy mode. The app ignores a list with a bad signature,
an expired list, a list that is too large, or a list older than the one it has
cached, and keeps the cached list.

`catalog.json` in this folder is the first list: Yappers' eu-1 and us-1 relays
and mailboxes.

## Get your relay or mailbox listed

Open a pull request against `yappersio/yappers-releases` that adds your entry
to `community/catalog.json`. Leave `catalog.sig` alone: Yappers signs the list
again after review.

### Requirements

- **Uptime.** It has run for at least 30 days with 99% uptime, and you plan to
  keep it running. Tell us in the pull request how you monitor it.
- **Contact.** Give a working `https` contact page or address where people and
  Yappers can reach you about outages and abuse. We remove entries whose
  contact stops working.
- **No-logging statement.** Publish a short statement at your contact URL: what
  you log, how long you keep it, and that you do not sell or share connection
  data. A relay sees IP addresses, who connects to whom and when, and could slow or
  drop traffic. A mailbox holds encrypted offline mail, sees when devices
  connect and how large messages are, and could fail to deliver. Neither can
  ever read messages. Say plainly what you keep.
- **Current software.** Run a current `yappers-relay` / mailbox release and
  update within two weeks of a security release.
- **Honest region.** `region` and `country` are where the server actually runs.

We may remove an entry at any time, for example after outages, an unreachable
contact, or a broken promise. People who already use it keep it selected. The
app labels it "no longer listed".

### Relay entry

```json
{
  "id": "your-name-1",
  "url": "https://relay.example.org/",
  "region": "Nordics",
  "country": "SE",
  "operator": { "name": "Example Collective", "contact": "https://example.org/relay" },
  "notes": "No logs kept. Up to 280 characters.",
  "quic_port": 7842
}
```

- `id`: lowercase letters, digits, `.`, `_` or `-`, 1 to 64 characters, unique
  in the list.
- `url`: your relay's `https` URL. No path, query or user info.
- `region`: up to 48 characters. `country`: an optional two-letter ISO code in
  capitals.
- `operator.name`: up to 64 characters. `operator.contact`: an `https` URL.
- `notes`: optional, up to 280 characters.
- `quic_port`: optional, for your information. The app uses relays exactly as a
  person typing the URL would.

### Mailbox entry

```json
{
  "id": "your-name-1",
  "region": "Nordics",
  "country": "SE",
  "operator": { "name": "Example Collective", "contact": "https://example.org/mailbox" },
  "notes": "Invite codes on request.",
  "access": "private",
  "store_id": "<32 lowercase hex>",
  "service_key": "<64 lowercase hex>",
  "catalog_entry": "<lowercase hex of your signed mailbox catalog entry>"
}
```

- `access`: `public` if anyone may sign up, `private` if only people you invite
  can.
- `store_id`, `service_key`, `catalog_entry`: the same values your server link
  carries (`yappers-relay` prints them), hex-encoded. The app checks the entry
  against your service key, as it checks a server link.
- A store id's key never changes. To rotate your key, add a new store id and
  keep the old entry until its users have moved. The app drops an entry that
  names a store id it already knows under a different key.

## Publishing (owner)

The list is signed with the catalog key. This is the same Ed25519 key pair the
Yapps and sticker catalogs use, and its public half is pinned in the app
(`MAIN_PUBLIC_KEY_HEX` / `BACKUP_PUBLIC_KEY_HEX` in
`apps/desktop/src-tauri/src/signed_catalog.rs`). The signature covers
`yappers-community-catalog-v1`, a NUL byte, then the file's exact bytes, so it
can never pass as a Yapps or sticker signature.

1. Merge the reviewed entries into `community/catalog.json` (start from this
   folder's `catalog.json`).
2. Sign it and set fresh timestamps:

   ```sh
   node tools/community-catalog/sign.mjs --key <path to catalog private key.pem> \
     --catalog <releases repo>/community/catalog.json --stamp-days 180
   ```

   The script rewrites `generated_at` and `expires_at`, writes `catalog.sig`
   beside the list, and prints the public key and its fingerprint. Check that
   they match the pinned main or backup key.
3. Commit both files to `yappersio/yappers-releases` on `main` in one commit.
4. Sign the list again before `expires_at`. After that date, apps stop showing
   it, but everyone keeps the relays and mailbox they chose, and the defaults
   always work.
