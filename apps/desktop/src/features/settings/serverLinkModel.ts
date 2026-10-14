// The network section's "Add your server" (self-hosting, 2026-10-14): a pasted server link,
// read by the backend, its relays and mailbox tested with the relay and mailbox tests the
// sections above use, then applied as both custom choices at once. A test's result is shown
// only beside the text it ran on.

import { commandErrorCode } from "../../bridge/backend";
import { testMailbox, type MailboxTestResult } from "../../bridge/mailboxSettingsBridge";
import { testRelay, type RelayTestResult } from "../../bridge/relaySettingsBridge";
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
  | "unavailable";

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
  const link = text.trim();
  if (link === "") return { kind: "refused", text, error: "empty" };
  let read: ServerLink;
  try {
    read = await tester.read(link);
  } catch (error) {
    const refusal = serverLinkError(commandErrorCode(error)) ?? "unavailable";
    return { kind: "refused", text, error: refusal };
  }
  const [relays, mailbox] = await Promise.all([
    Promise.all(
      read.relays.map(async (url) => ({
        url,
        result: await tester.relay(url).catch(() => UNAVAILABLE_RELAY),
      })),
    ),
    tester.mailbox(read.mailbox).catch(() => UNAVAILABLE_MAILBOX),
  ]);
  return { kind: "tested", text, relays, mailbox };
}

/** Why the link pasted as `text` is refused before anything is applied; `null` when it reads. */
export async function serverLinkTextError(
  text: string,
  read: (link: string) => Promise<ServerLink> = readServerLink,
): Promise<ServerLinkError | null> {
  const link = text.trim();
  if (link === "") return "empty";
  try {
    await read(link);
    return null;
  } catch (error) {
    return serverLinkError(commandErrorCode(error)) ?? "unavailable";
  }
}

/** What applying a link came to: applied, the link refused, or another refusal's code. */
export type ServerLinkApplyOutcome =
  | { kind: "applied"; applied: ServerLinkApplied }
  | { kind: "invalid"; error: ServerLinkError }
  | { kind: "refused"; code: string };

/** Applies the link pasted as `text` through `apply` (the bridge's `applyServerLink`). */
export async function applyServerLinkText(
  text: string,
  apply: (link: string) => Promise<ServerLinkApplied> = applyServerLink,
): Promise<ServerLinkApplyOutcome> {
  const link = text.trim();
  if (link === "") return { kind: "invalid", error: "empty" };
  try {
    return { kind: "applied", applied: await apply(link) };
  } catch (rejection) {
    const code = commandErrorCode(rejection);
    const error = serverLinkError(code);
    return error === null ? { kind: "refused", code } : { kind: "invalid", error };
  }
}
