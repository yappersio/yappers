// The account's mailbox choice (`mailboxSettingsBridge.ts`): which mailbox
// the HubCard names, falling back to this device while the operator's
// mailbox is unreachable, and a route test that answers in 312 ms (or not at
// all offline). A custom route is probed before it is adopted, as the
// backend does, so applying one offline is refused as unreachable.

import { LOCAL_ENDPOINT_ID } from "./fixtures/people.mjs";
import { hexId } from "./ids.mjs";
import { refuse } from "./scoped-context.mjs";

/** The endpoint id of the operator's hosted mailbox, the default choice. */
export const OPERATOR_MAILBOX_ENDPOINT_ID = hexId("endpoint:operator-mailbox");

function validRoute(route) {
  const hints = (value) =>
    Array.isArray(value) && value.every((hint) => typeof hint === "string" && hint.length > 0);
  return (
    typeof route === "object" &&
    route !== null &&
    typeof route.endpoint_id === "string" &&
    /^[0-9a-f]{64}$/u.test(route.endpoint_id) &&
    hints(route.direct_addresses) &&
    hints(route.relay_urls) &&
    route.direct_addresses.length + route.relay_urls.length > 0
  );
}

export function mailboxHandlers(context) {
  const { state } = context;

  return {
    mailbox_settings() {
      return structuredClone(state.mailbox);
    },
    set_mailbox_settings(args) {
      const input = args.settings ?? {};
      const mailbox = state.mailbox;
      switch (input.choice) {
        case "custom":
          if (!validRoute(input.route)) refuse("mailbox_route_invalid");
          if (context.offline) refuse("mailbox_unreachable");
          mailbox.choice = "custom";
          mailbox.customRoute = structuredClone(input.route);
          mailbox.effective = "custom";
          mailbox.effectiveEndpointId = input.route.endpoint_id;
          mailbox.fallbackReason = null;
          break;
        case "this_device":
          mailbox.choice = "this_device";
          mailbox.customRoute = null;
          mailbox.effective = "this_device";
          mailbox.effectiveEndpointId = LOCAL_ENDPOINT_ID;
          mailbox.fallbackReason = null;
          break;
        case "operator":
          mailbox.choice = "operator";
          mailbox.customRoute = null;
          mailbox.effective = mailbox.operatorAvailable ? "operator" : "this_device";
          mailbox.effectiveEndpointId = mailbox.operatorAvailable
            ? OPERATOR_MAILBOX_ENDPOINT_ID
            : LOCAL_ENDPOINT_ID;
          mailbox.fallbackReason = mailbox.operatorAvailable ? null : "operator_unavailable";
          break;
        default:
          refuse("mailbox_route_invalid");
      }
      return structuredClone(mailbox);
    },
    test_mailbox(args) {
      if (!validRoute(args.route)) return { ok: false, connectMs: null, error: "invalid_route" };
      if (context.offline || context.world.serverDown) {
        return { ok: false, connectMs: null, error: "unreachable" };
      }
      return { ok: true, connectMs: 312, error: null };
    },
  };
}
