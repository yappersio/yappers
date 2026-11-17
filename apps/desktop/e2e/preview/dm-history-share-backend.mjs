// #182 requester and friend fixtures: one conversation's share row per preview scenario.
// `history-share-*` ids name the state the screenshot shows; every other scenario answers an
// empty state, so the product's ordinary screens are untouched.

import { accountId } from "./ids.mjs";

const AIKO = accountId("aiko");
const REQUEST_ID = "ab".repeat(16);
const DAY_MS = 86_400_000;

function outgoing(state, now, extra = {}) {
  return {
    requestId: REQUEST_ID,
    days: 30,
    state,
    askedAtMs: now - 2 * 3_600_000,
    expiresAtMs: now + 7 * DAY_MS - 2 * 3_600_000,
    imported: 0,
    estimate: null,
    ...extra,
  };
}

function incoming(state, now) {
  return {
    peerAccountId: AIKO,
    requestId: REQUEST_ID,
    days: 30,
    state,
    receivedAtMs: now - 2 * 3_600_000,
    expiresAtMs: now + 7 * DAY_MS - 2 * 3_600_000,
    deviceAddedAtMs: now - 3 * 3_600_000,
  };
}

export function createDmHistoryShareBackend(scenario) {
  const state = () => {
    const now = Date.now();
    switch (scenario) {
      case "history-share-dialog-waiting":
        return { outgoing: outgoing("asked", now), incoming: null };
      case "history-share-dialog-getting":
        return {
          outgoing: outgoing("getting", now, { imported: 180, estimate: 640 }),
          incoming: null,
        };
      case "history-share-dialog-done":
        return {
          outgoing: outgoing("done", now, { imported: 640, estimate: 640 }),
          incoming: null,
        };
      case "history-share-dialog-ended":
        return {
          outgoing: outgoing("ended", now, { imported: 120, estimate: 640 }),
          incoming: null,
        };
      case "history-share-dialog-no-answer":
        return { outgoing: outgoing("expired", now), incoming: null };
      case "history-share-approval":
      case "history-share-dialog-approval":
        return { outgoing: null, incoming: incoming("pending", now) };
      case "history-share-approval-sending":
        return { outgoing: null, incoming: incoming("sending", now) };
      case "history-share-approval-sent":
        return { outgoing: null, incoming: incoming("sent", now) };
      case "history-share-drawer":
        return {
          outgoing: outgoing("getting", now, { imported: 180, estimate: 640 }),
          incoming: null,
        };
      default:
        return { outgoing: null, incoming: null };
    }
  };

  return {
    handles(command) {
      // Every scenario answers these reads (the empty state outside `history-share-*`); the
      // ordinary chats ask for the share row as they mount.
      return command.startsWith("dm_history_share_");
    },
    invoke(command, args) {
      switch (command) {
        case "dm_history_share_state":
          return state();
        case "dm_history_share_pending": {
          const row = state().incoming;
          return row !== null && row.state === "pending" ? [row] : [];
        }
        case "dm_history_share_ask":
          return outgoing("asked", Date.now(), { days: args.days ?? 30 });
        case "dm_history_share_cancel":
          return null;
        case "dm_history_share_approve":
          return incoming("approved", Date.now());
        case "dm_history_share_decline":
          return null;
        case "dm_history_share_stop":
          return incoming("stopped", Date.now());
        default:
          return null;
      }
    },
  };
}
