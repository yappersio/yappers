import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import { parseMailboxSource, type MailboxCatalogSource } from "./mailboxSettingsBridge";
import { commandErrorCode } from "./commandErrors";
import { array, assertBoolean, assertClosedValue, exactKeys, record } from "./scopedValidation";

// The community relay and mailbox list (`src-tauri/src/community_catalog`):
// a signed file in the public releases repository naming relays and
// mailboxes other people run. The host fetches and verifies it; privacy mode
// never fetches. Ticking a relay edits the custom relay draft; choosing a
// mailbox runs the existing mailbox change flow.

/** `none` reads the cache, `open` refreshes an hour-old cache, `manual` always tries. */
export type CommunityTrigger = "none" | "open" | "manual";

export const COMMUNITY_ERRORS = [
  "offline", "too_large", "bad_signature", "invalid", "needs_newer_app", "expired", "stale",
] as const;
export type CommunityError = (typeof COMMUNITY_ERRORS)[number];

export const MAILBOX_ACCESS = ["public", "private"] as const;
export type MailboxAccess = (typeof MAILBOX_ACCESS)[number];

export interface CommunityRelay {
  id: string;
  url: string;
  region: string;
  country: string | null;
  operatorName: string;
  operatorContact: string;
  notes: string | null;
  quicPort: number | null;
}

export interface CommunityMailbox {
  id: string;
  region: string;
  country: string | null;
  operatorName: string;
  operatorContact: string;
  notes: string | null;
  access: MailboxAccess;
  /** 32 lowercase hex, as `MailboxSettings.configuredStores` spells store ids. */
  storeId: string;
  source: MailboxCatalogSource;
}

export interface CommunityCatalog {
  /** Privacy mode (or the local network): the host did not fetch, by rule. */
  privacyBlocked: boolean;
  /** When the shown list was fetched; `null` when there is none. */
  fetchedAtMs: number | null;
  generatedAtMs: number | null;
  /** Why the last refresh did not replace the list; the list shown is the saved one. */
  error: CommunityError | null;
  relays: CommunityRelay[];
  mailboxes: CommunityMailbox[];
  /** Entries the person uses that the newest list no longer names. */
  retiredRelays: CommunityRelay[];
  retiredMailboxes: CommunityMailbox[];
}

const MAX_ENTRIES = 64;

function text(value: unknown, field: string): string {
  if (typeof value !== "string" || value.length === 0) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  return value;
}

function optionalText(value: unknown, field: string): string | null {
  return value === null ? null : text(value, field);
}

function optionalTime(value: unknown, field: string): number | null {
  if (value === null) return null;
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  return value;
}

function https(value: unknown, field: string): string {
  const url = text(value, field);
  if (!url.startsWith("https://")) throw new BridgeValidationError(`${field} is invalid`);
  return url;
}

function entries<T>(value: unknown, field: string, parse: (entry: unknown) => T): T[] {
  const list = array(value, field);
  if (list.length > MAX_ENTRIES) throw new BridgeValidationError(`${field} has too many entries`);
  return list.map(parse);
}

function parseRelay(value: unknown): CommunityRelay {
  const field = "Community relay";
  const relay = record(value, field);
  exactKeys(relay, ["id", "url", "region", "country", "operatorName", "operatorContact", "notes", "quicPort"], field);
  const quicPort = relay.quicPort;
  if (quicPort !== null && (typeof quicPort !== "number" || !Number.isInteger(quicPort) || quicPort < 1 || quicPort > 65535)) {
    throw new BridgeValidationError(`${field} quicPort is invalid`);
  }
  return {
    id: text(relay.id, `${field} id`),
    url: https(relay.url, `${field} url`),
    region: text(relay.region, `${field} region`),
    country: optionalText(relay.country, `${field} country`),
    operatorName: text(relay.operatorName, `${field} operatorName`),
    operatorContact: https(relay.operatorContact, `${field} operatorContact`),
    notes: optionalText(relay.notes, `${field} notes`),
    quicPort: quicPort as number | null,
  };
}

function parseMailbox(value: unknown): CommunityMailbox {
  const field = "Community mailbox";
  const mailbox = record(value, field);
  exactKeys(mailbox, ["id", "region", "country", "operatorName", "operatorContact", "notes", "access", "storeId", "source"], field);
  assertClosedValue(mailbox.access, MAILBOX_ACCESS, `${field} access`);
  const storeId = text(mailbox.storeId, `${field} storeId`);
  if (!/^[0-9a-f]{32}$/u.test(storeId)) throw new BridgeValidationError(`${field} storeId is invalid`);
  return {
    id: text(mailbox.id, `${field} id`),
    region: text(mailbox.region, `${field} region`),
    country: optionalText(mailbox.country, `${field} country`),
    operatorName: text(mailbox.operatorName, `${field} operatorName`),
    operatorContact: https(mailbox.operatorContact, `${field} operatorContact`),
    notes: optionalText(mailbox.notes, `${field} notes`),
    access: mailbox.access,
    storeId,
    source: parseMailboxSource(mailbox.source, `${field} source`),
  };
}

export function parseCommunityCatalog(value: unknown): CommunityCatalog {
  const field = "Community catalog";
  const body = record(value, field);
  exactKeys(body, [
    "privacyBlocked", "fetchedAtMs", "generatedAtMs", "error", "relays", "mailboxes", "retiredRelays", "retiredMailboxes",
  ], field);
  assertBoolean(body.privacyBlocked, `${field} privacyBlocked`);
  if (body.error !== null) assertClosedValue(body.error, COMMUNITY_ERRORS, `${field} error`);
  return {
    privacyBlocked: body.privacyBlocked,
    fetchedAtMs: optionalTime(body.fetchedAtMs, `${field} fetchedAtMs`),
    generatedAtMs: optionalTime(body.generatedAtMs, `${field} generatedAtMs`),
    error: body.error as CommunityError | null,
    relays: entries(body.relays, `${field} relays`, parseRelay),
    mailboxes: entries(body.mailboxes, `${field} mailboxes`, parseMailbox),
    retiredRelays: entries(body.retiredRelays, `${field} retiredRelays`, parseRelay),
    retiredMailboxes: entries(body.retiredMailboxes, `${field} retiredMailboxes`, parseMailbox),
  };
}

export async function getCommunityCatalog(trigger: CommunityTrigger): Promise<CommunityCatalog> {
  return parseCommunityCatalog(await invoke("community_catalog", { trigger }));
}

/** The backend's refusal of a check in privacy mode or on the local network; nothing was dialed. */
export const COMMUNITY_CHECK_REFUSED = "community_check_private";

/** A listed entry's connect time in ms, `null` when it did not answer, or `"refused"` by the backend's own privacy rule. */
export type CommunityCheck = number | null | "refused";

function checkAnswer(value: unknown): number | null {
  const answer = record(value, "Community check");
  return answer.ok === true && typeof answer.connectMs === "number" ? answer.connectMs : null;
}

async function checked(run: () => Promise<unknown>): Promise<CommunityCheck> {
  try {
    return checkAnswer(await run());
  } catch (error) {
    if (commandErrorCode(error) === COMMUNITY_CHECK_REFUSED) return "refused";
    throw error;
  }
}

/** Checks a listed relay; the backend refuses before dialing unless the connection mode is standard. */
export function checkCommunityRelay(url: string): Promise<CommunityCheck> {
  return checked(() => invoke("community_check_relay", { url }));
}

/** Checks a listed mailbox; refused the same way. */
export function checkCommunityMailbox(source: MailboxCatalogSource): Promise<CommunityCheck> {
  return checked(() => invoke("community_check_mailbox", { source }));
}
