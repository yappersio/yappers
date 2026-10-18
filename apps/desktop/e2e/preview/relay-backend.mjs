// The relay choice (`relaySettingsBridge.ts`): the default relays or up to
// three of the user's own, a relay test that connects in 284 ms (or not at
// all offline), and the `relay-status-changed` event a change sends, each
// status numbered by `seq` as the backend's publisher numbers them. A server
// link (`serverLinkBridge.ts`) is read with a short copy of the backend's
// rules and applied as both custom choices, its mailbox refused offline, and
// `use_default_server` takes both back. A changed custom choice is probed
// first, as the backend does: offline, or with the server down, its first
// relay stays silent.

import { OPERATOR_MAILBOX_ENDPOINT_ID } from "./mailbox-backend.mjs";
import { refuse } from "./scoped-context.mjs";

export const RELAY_STATUS_CHANGED_EVENT = "relay-status-changed";

const MAX_CUSTOM_RELAYS = 3;

/** How long the preview takes to connect to a newly chosen relay. */
const RELAY_CONNECT_DELAY_MS = 1_200;

/**
 * The canonical URL of a relay address the backend takes, else `null`: a
 * short copy of the rules `relaySettingsModel.ts` checks.
 */
function canonicalRelayUrl(text) {
  if (typeof text !== "string") return null;
  let url;
  try {
    url = new URL(text.trim());
  } catch {
    return null;
  }
  const loopback =
    url.hostname === "localhost" || url.hostname === "[::1]" || /^127\./u.test(url.hostname);
  const schemeAllowed = url.protocol === "https:" || (url.protocol === "http:" && loopback);
  const malformed =
    url.username !== "" ||
    url.password !== "" ||
    url.href.includes("?") ||
    url.href.includes("#") ||
    url.pathname !== "/";
  return schemeAllowed && !malformed ? url.href : null;
}

const SERVER_LINK_PREFIX = "yappers-server:";
const MAX_SERVER_LINK_BYTES = 8 * 1024;

/** The link `text` names, as `read_server_link` answers it; refuses as the backend would. */
function readServerLink(text) {
  if (typeof text !== "string") refuse("server_link_malformed");
  if (text.length > MAX_SERVER_LINK_BYTES) refuse("server_link_too_long");
  const trimmed = text.trim();
  if (!trimmed.startsWith(SERVER_LINK_PREFIX)) refuse("server_link_malformed");
  let value;
  try {
    const encoded = trimmed.slice(SERVER_LINK_PREFIX.length);
    if (!/^[A-Za-z0-9_-]*$/u.test(encoded)) throw new Error("not base64url");
    const binary = atob(encoded.replaceAll("-", "+").replaceAll("_", "/"));
    const bytes = Uint8Array.from(binary, (char) => char.charCodeAt(0));
    value = JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    refuse("server_link_malformed");
  }
  if (typeof value !== "object" || value === null) refuse("server_link_malformed");
  if (typeof value.v !== "number") refuse("server_link_malformed");
  if (value.v !== 1) refuse("server_link_version");
  const relays = Array.isArray(value.relays) ? value.relays.map(canonicalRelayUrl) : [];
  if (relays.length === 0 || relays.length > MAX_CUSTOM_RELAYS) refuse("server_link_relays");
  if (relays.some((url) => url === null || !url.startsWith("https:"))) refuse("server_link_relays");
  const mailbox = value.mailbox ?? {};
  const route = {
    endpoint_id: mailbox.endpoint_id,
    direct_addresses: mailbox.direct_addresses ?? [],
    relay_urls: mailbox.relay_urls ?? [],
  };
  if (!/^[0-9a-f]{64}$/u.test(route.endpoint_id ?? "") || route.relay_urls.length === 0) {
    refuse("server_link_mailbox");
  }
  return { relays, mailbox: route, pkarr: value.pkarr ?? null };
}

/** A refusal naming the refused relay URL, as `set_relay_settings` rejects one. */
function refuseEntry(code, entry) {
  throw { code, entry };
}

export function relayHandlers(context) {
  const { state } = context;

  function publish(kind, home) {
    const status = { kind, home, seq: state.relays.status.seq + 1 };
    state.relays.status = status;
    context.emit(RELAY_STATUS_CHANGED_EVENT, { status: structuredClone(status), notice: null });
  }

  return {
    relay_settings() {
      return structuredClone(state.relays);
    },
    set_relay_settings(args) {
      const input = args.settings ?? {};
      const relays = state.relays;
      const running = relays.applies && !context.offline;
      switch (input.choice) {
        case "default":
          relays.choice = "default";
          relays.urls = [];
          relays.pkarr = null;
          if (running) publish("default", null);
          break;
        case "custom": {
          const urls = Array.isArray(input.urls) ? input.urls : [];
          if (urls.length === 0) refuse("relay_urls_empty");
          if (urls.length > MAX_CUSTOM_RELAYS) refuse("relay_urls_too_many");
          const canonical = [];
          urls.forEach((url, entry) => {
            const next = canonicalRelayUrl(url);
            if (next === null) refuseEntry("relay_url_invalid", entry);
            if (canonical.includes(next)) refuseEntry("relay_url_duplicate", entry);
            canonical.push(next);
          });
          const unchanged =
            relays.choice === "custom" &&
            relays.urls.length === canonical.length &&
            relays.urls.every((url, index) => url === canonical[index]);
          if (!unchanged && (context.offline || context.world.serverDown)) refuseEntry("relay_unreachable", 0);
          relays.choice = "custom";
          relays.urls = canonical;
          if (running) {
            const [home] = canonical;
            publish("custom_connecting", null);
            context.later(() => {
              if (relays.choice === "custom" && relays.urls[0] === home) {
                publish("custom", home);
              }
            }, RELAY_CONNECT_DELAY_MS);
          }
          break;
        }
        default:
          refuse("relay_settings_unavailable");
      }
      return structuredClone(relays);
    },
    read_server_link(args) {
      return readServerLink(args.link);
    },
    apply_server_link(args) {
      const link = readServerLink(args.link);
      // Offline, the first relay is the first probe that stays silent.
      if (context.offline) throw { code: "server_link_relay_unreachable", entry: 0 };
      const mailbox = state.mailbox;
      mailbox.choice = "custom";
      mailbox.customRoute = structuredClone(link.mailbox);
      mailbox.effective = "custom";
      mailbox.effectiveEndpointId = link.mailbox.endpoint_id;
      mailbox.fallbackReason = null;
      const relays = state.relays;
      relays.choice = "custom";
      relays.urls = link.relays;
      relays.pkarr = link.pkarr;
      if (relays.applies) {
        const [home] = link.relays;
        publish("custom_connecting", null);
        context.later(() => {
          if (relays.choice === "custom" && relays.urls[0] === home) publish("custom", home);
        }, RELAY_CONNECT_DELAY_MS);
      }
      return { relays: structuredClone(relays), mailbox: structuredClone(mailbox) };
    },
    use_default_server() {
      const mailbox = state.mailbox;
      mailbox.choice = "operator";
      mailbox.customRoute = null;
      mailbox.effective = "operator";
      mailbox.effectiveEndpointId = OPERATOR_MAILBOX_ENDPOINT_ID;
      mailbox.fallbackReason = null;
      const relays = state.relays;
      relays.choice = "default";
      relays.urls = [];
      relays.pkarr = null;
      if (relays.applies && !context.offline) publish("default", null);
      return { relays: structuredClone(relays), mailbox: structuredClone(mailbox) };
    },
    test_relay(args) {
      if (canonicalRelayUrl(args.url) === null) {
        return { ok: false, connectMs: null, error: "invalid_url" };
      }
      if (context.offline || context.world.serverDown) {
        return { ok: false, connectMs: null, error: "unreachable" };
      }
      return { ok: true, connectMs: 284, error: null };
    },
  };
}
