// The community relay and mailbox list (`communityCatalogBridge.ts`): Yappers' own two
// relays and mailbox plus one relay and one mailbox other people run. Privacy mode never
// fetches, as the host refuses: the saved list still answers, flagged `privacyBlocked`. A
// custom relay at Old Harbour's address reads as one the newest list no longer names.

import { OPERATOR_MAILBOX_STORE_ID, PREVIEW_MAILBOX_SOURCE, sourceId } from "./mailbox-backend.mjs";

const FETCHED_AT_MS = Date.UTC(2026, 10, 28, 9, 30);
const GENERATED_AT_MS = Date.UTC(2026, 10, 27);

const yappers = { operatorName: "Yappers", operatorContact: "https://yappers.io/", notes: null, quicPort: null };

const RELAYS = [
  { id: "yappers-eu-1", url: "https://eu-1.relay.yappers.io/", region: "Europe", country: "DE", ...yappers },
  { id: "yappers-us-1", url: "https://us-1.relay.yappers.io/", region: "United States", country: "US", ...yappers },
  {
    id: "nordic-commons", url: "https://relay.nordic-commons.example/", region: "Nordics", country: "SE",
    operatorName: "Nordic Commons", operatorContact: "https://nordic-commons.example/contact",
    notes: "No logs kept. Run on renewable power.", quicPort: 7842,
  },
];

const RETIRED_RELAY = {
  id: "old-harbour", url: "https://relay.old-harbour.example/", region: "Netherlands", country: "NL",
  operatorName: "Old Harbour", operatorContact: "https://old-harbour.example/",
  notes: null, quicPort: null,
};

function hexBytes(hex) {
  return Array.from({ length: hex.length / 2 }, (_, index) => Number.parseInt(hex.slice(index * 2, index * 2 + 2), 16));
}

const operatorSource = { storeId: hexBytes(OPERATOR_MAILBOX_STORE_ID), serviceKey: Array(32).fill(9), catalogEntry: [0] };

const MAILBOXES = [
  {
    id: "yappers-eu-1", region: "Europe", country: "DE", operatorName: "Yappers",
    operatorContact: "https://yappers.io/", notes: null, access: "public",
    storeId: OPERATOR_MAILBOX_STORE_ID, source: operatorSource,
  },
  {
    id: "nordic-commons", region: "Nordics", country: "SE", operatorName: "Nordic Commons",
    operatorContact: "https://nordic-commons.example/contact", notes: "Invite codes on request.",
    access: "private", storeId: sourceId(PREVIEW_MAILBOX_SOURCE), source: PREVIEW_MAILBOX_SOURCE,
  },
];

export function communityCatalogHandlers(context, isPrivate) {
  const { state } = context;
  // The host refuses a check of a listed service in privacy mode before dialing anything.
  const check = (connectMs) => {
    if (isPrivate()) throw { code: "community_check_private" };
    if (context.offline) return { ok: false, connectMs: null, error: "unreachable" };
    return { ok: true, connectMs, error: null };
  };
  return {
    community_check_relay: () => check(284),
    community_check_mailbox: () => check(312),
    community_catalog(args) {
      if (!["none", "open", "manual"].includes(args.trigger)) throw { code: "invalid_request" };
      const privacyBlocked = isPrivate();
      const fetchFailed = !privacyBlocked && args.trigger === "manual" && context.offline;
      return {
        privacyBlocked,
        fetchedAtMs: FETCHED_AT_MS,
        generatedAtMs: GENERATED_AT_MS,
        error: fetchFailed ? "offline" : null,
        relays: structuredClone(RELAYS),
        mailboxes: structuredClone(MAILBOXES),
        retiredRelays: state.relays.urls.includes(RETIRED_RELAY.url) ? [structuredClone(RETIRED_RELAY)] : [],
        retiredMailboxes: [],
      };
    },
  };
}
