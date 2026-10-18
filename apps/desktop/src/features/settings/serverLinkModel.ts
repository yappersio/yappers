// The network section's "Add your server" (self-hosting, 2026-10-14): a pasted server link,
// read by the backend, its relays and mailbox tested with the relay and mailbox tests the
// sections above use, then applied as both custom choices at once. A test's result is shown
// only beside the text it ran on.

import { commandErrorCode } from "../../bridge/backend";
import { testMailbox, type MailboxTestResult } from "../../bridge/mailboxSettingsBridge";
import {
  relaySettingsRefusal,
  testRelay,
  type RelayTestResult,
} from "../../bridge/relaySettingsBridge";
import { relayHost } from "./relaySettingsModel";
import {
  applyServerLink,
  readServerLink,
  type ServerLink,
  type ServerLinkApplied,
} from "../../bridge/serverLinkBridge";

/** Why a pasted link is refused: nothing pasted, a backend `server_link_*` code, or no answer. */
export type ServerLinkError =
  | "empty"
  | "too_long"
  | "malformed"
  | "version"
  | "relays"
  | "mailbox"
  | "pkarr"
  | "unavailable"
  | (string & {});

const LINK_ERRORS: Readonly<Record<string, ServerLinkError>> = {
  server_link_too_long: "too_long",
  server_link_malformed: "malformed",
  server_link_version: "version",
  server_link_relays: "relays",
  server_link_mailbox: "mailbox",
  server_link_pkarr: "pkarr",
};

/** A refusal's code as the link error it names, `null` for a code about something else. */
export function serverLinkError(code: string): ServerLinkError | null {
  return LINK_ERRORS[code] ?? null;
}

/** One relay of the link and its test. */
export interface ServerRelayTest {
  url: string;
  result: RelayTestResult;
}

export type ServerLinkTest =
  | { kind: "idle" }
  | { kind: "testing"; text: string }
  | { kind: "refused"; text: string; error: ServerLinkError }
  | { kind: "tested"; text: string; relays: ServerRelayTest[]; mailbox: MailboxTestResult };

export const IDLE_SERVER_LINK_TEST: ServerLinkTest = { kind: "idle" };

/** `test` as it reads beside the field now holding `text`: a test of an older text is not shown. */
export function serverLinkTestFor(test: ServerLinkTest, text: string): ServerLinkTest {
  return test.kind !== "idle" && test.text === text ? test : IDLE_SERVER_LINK_TEST;
}

/** What a server test needs; the bridge's commands outside tests. */
export interface ServerLinkTester {
  read(link: string): Promise<ServerLink>;
  relay(url: string): Promise<RelayTestResult>;
  mailbox(route: ServerLink["mailbox"]): Promise<MailboxTestResult>;
}

const BRIDGE_TESTER: ServerLinkTester = {
  read: readServerLink,
  relay: testRelay,
  mailbox: testMailbox,
};

const UNAVAILABLE_RELAY: RelayTestResult = { ok: false, connectMs: null, error: "unavailable" };
const UNAVAILABLE_MAILBOX: MailboxTestResult = { ok: false, connectMs: null, error: "unavailable" };

/**
 * Reads the link pasted as `text` and tests each of its relays and its mailbox at once; a
 * refused link tests nothing, and a test that cannot run reads as "unavailable".
 */
export async function testServerLinkText(
  text: string,
  tester: ServerLinkTester = BRIDGE_TESTER,
): Promise<ServerLinkTest> {
  const link = normalizeServerLinkText(text);
  if (link === "") return { kind: "refused", text, error: "empty" };
  let read: ServerLink;
  try {
    read = await tester.read(link);
  } catch (error) {
    const code = commandErrorCode(error);
    const refusal = serverLinkError(code) ?? code;
    return { kind: "refused", text, error: refusal };
  }
  const [relays, mailbox] = await Promise.all([
    Promise.all(
      read.relays.map(async (url) => ({
        url,
        result: await tester.relay(url).catch((error: unknown) => ({ ...UNAVAILABLE_RELAY, code: commandErrorCode(error) })),
      })),
    ),
    tester.mailbox(read.mailbox).catch((error: unknown) => ({ ...UNAVAILABLE_MAILBOX, code: commandErrorCode(error) })),
  ]);
  return { kind: "tested", text, relays, mailbox };
}

const LINK_PREFIX = "yappers-server:";

/**
 * The link as the backend reads it (#27): the whitespace a terminal's line wrap puts inside it goes,
 * and the bare part after "yappers-server:" gets that prefix back; an empty paste stays empty.
 */
export function normalizeServerLinkText(text: string): string {
  const link = text.replace(/\s+/gu, "");
  if (link === "") return "";
  return link.toLowerCase().startsWith(LINK_PREFIX) ? LINK_PREFIX + link.slice(LINK_PREFIX.length) : LINK_PREFIX + link;
}

/** The link pasted as `text`, read before anything is applied, or why it is refused. */
export async function readServerLinkText(
  text: string,
  read: (link: string) => Promise<ServerLink> = readServerLink,
): Promise<{ ok: true; link: ServerLink } | { ok: false; error: ServerLinkError }> {
  const link = normalizeServerLinkText(text);
  if (link === "") return { ok: false, error: "empty" };
  try {
    return { ok: true, link: await read(link) };
  } catch (error) {
    const code = commandErrorCode(error);
    return { ok: false, error: serverLinkError(code) ?? code };
  }
}

/** The hosts a link names, for the question before it applies: its relays, then its mailbox's. */
export function serverLinkHosts(link: ServerLink): { relays: string[]; mailbox: string[] } {
  const unique = (hosts: string[]) => [...new Set(hosts)];
  const mailboxRelays = unique(link.mailbox.relay_urls.map(relayHost));
  return {
    relays: unique(link.relays.map(relayHost)),
    mailbox:
      mailboxRelays.length > 0
        ? mailboxRelays
        : unique(link.mailbox.direct_addresses.map(addressHost)),
  };
}

/** The host of a `host:port` or `[v6]:port` direct address. */
function addressHost(address: string): string {
  const port = address.lastIndexOf(":");
  return port > 0 ? address.slice(0, port) : address;
}

/**
 * What applying a link came to: applied, the link refused, its relay at `entry` silent, or
 * another refusal's code.
 */
export type ServerLinkApplyOutcome =
  | { kind: "applied"; applied: ServerLinkApplied }
  | { kind: "invalid"; error: ServerLinkError }
  | { kind: "relay_unreachable"; entry: number }
  | { kind: "refused"; code: string };

/** Applies the link pasted as `text` through `apply` (the bridge's `applyServerLink`). */
export async function applyServerLinkText(
  text: string,
  apply: (link: string) => Promise<ServerLinkApplied> = applyServerLink,
): Promise<ServerLinkApplyOutcome> {
  const link = normalizeServerLinkText(text);
  if (link === "") return { kind: "invalid", error: "empty" };
  try {
    return { kind: "applied", applied: await apply(link) };
  } catch (rejection) {
    const { code, entry } = relaySettingsRefusal(rejection);
    if (code === "server_link_relay_unreachable" && entry !== null) {
      return { kind: "relay_unreachable", entry };
    }
    const error = serverLinkError(code);
    return error === null ? { kind: "refused", code } : { kind: "invalid", error };
  }
}
