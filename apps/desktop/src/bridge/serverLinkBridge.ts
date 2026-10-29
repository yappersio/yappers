import { BridgeValidationError } from "./commandErrors";
// Server link bridge (self-hosting, 2026-10-14): one pasted line naming an
// operator's relays and mailbox, which `deploy/selfhost/install.sh` prints.
// Mirrors the two Tauri commands registered from
// `src-tauri/src/server_link_commands.rs`, whose decoding, DTOs and apply
// live in `src-tauri/src/state/server_link.rs`: `read_server_link` decodes a
// link only, `apply_server_link` makes its relays and its mailbox this
// device's custom choices with one network restart, and `use_default_server`
// takes both back to the defaults with one restart. The link's rules are the
// backend's; nothing here decodes it.

import { invoke } from "@tauri-apps/api/core";

import {
  parseMailboxSource,
  parseMailboxSettings,
  type MailboxCatalogSource,
  type MailboxSettings,
} from "./mailboxSettingsBridge";
import { MAX_CUSTOM_RELAYS, parseRelaySettings, type RelaySettings } from "./relaySettingsBridge";
import { array, exactKeys, record } from "./scopedValidation";

/** The stable codes a refused link carries (`ServerLinkError::code`). */
export const SERVER_LINK_ERROR_CODES = [
  "server_link_too_long",
  "server_link_malformed",
  "server_link_version",
  "server_link_relays",
  "server_link_mailbox",
  "server_link_pkarr",
] as const;

export type ServerLinkErrorCode = (typeof SERVER_LINK_ERROR_CODES)[number];

/** A decoded link: its relays, canonical, its mailbox's route, and its pkarr relay. */
export interface ServerLink {
  relays: string[];
  mailbox: MailboxCatalogSource;
  pkarr: string | null;
}

/** The relay and mailbox settings once a link applied. */
export interface ServerLinkApplied {
  relays: RelaySettings;
  mailbox: MailboxSettings;
}

function nonEmptyString(value: unknown, field: string): string {
  if (typeof value !== "string" || value.length === 0) throw new BridgeValidationError(`${field} is invalid`);
  return value;
}

function parseServerLink(value: unknown): ServerLink {
  const context = "Server link response";
  const link = record(value, context);
  exactKeys(link, ["relays", "mailbox", "pkarr"], context);
  const relays = array(link.relays, `${context} relays`).map((url) =>
    nonEmptyString(url, `${context} relays`),
  );
  if (relays.length === 0 || relays.length > MAX_CUSTOM_RELAYS) {
    throw new BridgeValidationError(`${context} relays are invalid`);
  }
  return {
    relays,
    mailbox: parseMailboxSource(link.mailbox, `${context} mailbox`),
    pkarr: link.pkarr === null ? null : nonEmptyString(link.pkarr, `${context} pkarr`),
  };
}

function parseServerLinkApplied(value: unknown): ServerLinkApplied {
  const context = "Server link apply response";
  const applied = record(value, context);
  exactKeys(applied, ["relays", "mailbox"], context);
  return {
    relays: parseRelaySettings(applied.relays),
    mailbox: parseMailboxSettings(applied.mailbox),
  };
}

function linkArgument(link: string): string {
  if (typeof link !== "string") throw new BridgeValidationError("link is invalid");
  return link;
}

/** Decodes `link`; a refused link rejects with `{ code }`, a {@link ServerLinkErrorCode}. */
export async function readServerLink(link: string): Promise<ServerLink> {
  return invoke<unknown>("read_server_link", { link: linkArgument(link) }).then(parseServerLink);
}

/**
 * Applies `link`'s relays and mailbox; a refusal rejects with the backend's `{ code }`: a
 * `server_link_*` code, or a mailbox or relay settings code (the mailbox did not answer, a
 * rotation is in its grace, the settings are unavailable).
 */
export async function applyServerLink(link: string): Promise<ServerLinkApplied> {
  return invoke<unknown>("apply_server_link", { link: linkArgument(link) }).then(
    parseServerLinkApplied,
  );
}

/**
 * Makes the default relays and the Yappers mailbox this device's choices together, with one
 * network restart; a refusal rejects with a mailbox or relay settings code.
 */
export async function applyDefaultServer(): Promise<ServerLinkApplied> {
  return invoke<unknown>("use_default_server").then(parseServerLinkApplied);
}
