// The relay choice (`relaySettingsBridge.ts`): the default relays or up to
// three of the user's own, a relay test that connects in 284 ms (or not at
// all offline), and the `relay-status-changed` event a change sends, each
// status numbered by `seq` as the backend's publisher numbers them.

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
    test_relay(args) {
      if (canonicalRelayUrl(args.url) === null) {
        return { ok: false, connectMs: null, error: "invalid_url" };
      }
      if (context.offline) return { ok: false, connectMs: null, error: "unreachable" };
      return { ok: true, connectMs: 284, error: null };
    },
  };
}
