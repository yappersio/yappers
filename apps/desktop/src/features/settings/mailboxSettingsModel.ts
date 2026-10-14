import { commandErrorCode } from "../../bridge/backend";
import {
  parseMailboxRoute,
  setMailboxSettings,
  testMailbox,
  type MailboxChoice,
  type MailboxRoute,
  type MailboxSettingInput,
  type MailboxSettings,
  type MailboxTestError,
  type MailboxTestResult,
} from "../../bridge/mailboxSettingsBridge";

/** The largest route file the backend reads (`MAX_MAILBOX_ROUTE_FILE_BYTES` in `hub-mailbox`). */
export const MAX_MAILBOX_ROUTE_BYTES = 16 * 1024;

/** The mailbox section's form: the chosen mailbox, and the custom route as the user pasted it. */
export interface MailboxDraft {
  choice: MailboxChoice;
  customText: string;
}

/** Why a pasted custom route is not sent. */
export type MailboxRouteTextError = "empty" | "too_large" | "not_json" | "shape";

export type MailboxRouteText =
  | { ok: true; route: MailboxRoute }
  | { ok: false; error: MailboxRouteTextError };

/** What applying a draft came to: applied, never sent because its custom route is malformed, or refused by the backend with its stable code. */
export type MailboxApplyOutcome =
  | { kind: "applied"; settings: MailboxSettings }
  | { kind: "invalid"; error: MailboxRouteTextError }
  | { kind: "refused"; code: string };

export function toMailboxDraft(settings: MailboxSettings): MailboxDraft {
  return {
    choice: settings.choice,
    customText:
      settings.customRoute === null ? "" : JSON.stringify(settings.customRoute, null, 2),
  };
}

/** Whether `draft` asks for another mailbox than `settings` hold: another choice or route text. */
export function mailboxDraftDirty(draft: MailboxDraft, settings: MailboxSettings): boolean {
  const saved = toMailboxDraft(settings);
  return (
    draft.choice !== saved.choice ||
    (draft.choice === "custom" && draft.customText.trim() !== saved.customText.trim())
  );
}

/**
 * A pasted route file, in the shape `hub-mailbox --write-client-config`
 * writes: an object with a 64-character lowercase hex `endpoint_id` and
 * `direct_addresses`/`relay_urls` string lists, which default to empty as
 * the backend reads them, and no other key. Whether the hints themselves
 * reach a mailbox is the backend's to check.
 */
export function parseMailboxRouteText(text: string): MailboxRouteText {
  const trimmed = text.trim();
  if (trimmed === "") return { ok: false, error: "empty" };
  if (new TextEncoder().encode(trimmed).length > MAX_MAILBOX_ROUTE_BYTES) {
    return { ok: false, error: "too_large" };
  }
  let value: unknown;
  try {
    value = JSON.parse(trimmed);
  } catch {
    return { ok: false, error: "not_json" };
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return { ok: false, error: "shape" };
  }
  try {
    return {
      ok: true,
      route: parseMailboxRoute({ direct_addresses: [], relay_urls: [], ...value }, "route"),
    };
  } catch {
    return { ok: false, error: "shape" };
  }
}

/** The command input `draft` asks for, its custom route checked first. */
export function mailboxSettingInput(
  draft: MailboxDraft,
): { ok: true; input: MailboxSettingInput } | { ok: false; error: MailboxRouteTextError } {
  if (draft.choice !== "custom") return { ok: true, input: { choice: draft.choice } };
  const parsed = parseMailboxRouteText(draft.customText);
  return parsed.ok
    ? { ok: true, input: { choice: "custom", route: parsed.route } }
    : parsed;
}

/** Applies `draft` through `apply` (the bridge's `setMailboxSettings`); a malformed custom route is never sent. */
export async function applyMailboxDraft(
  draft: MailboxDraft,
  apply: (input: MailboxSettingInput) => Promise<MailboxSettings> = setMailboxSettings,
): Promise<MailboxApplyOutcome> {
  const input = mailboxSettingInput(draft);
  if (!input.ok) return { kind: "invalid", error: input.error };
  try {
    return { kind: "applied", settings: await apply(input.input) };
  } catch (error) {
    return { kind: "refused", code: commandErrorCode(error) };
  }
}

// -- Testing the pasted route --

/** The route test of the custom field, for the text it ran on: a result is shown only beside that text. */
export type MailboxRouteTest =
  | { kind: "idle" }
  | { kind: "testing"; text: string }
  | { kind: "connected"; text: string; connectMs: number }
  | { kind: "refused"; text: string; error: MailboxRouteTextError }
  | { kind: "failed"; text: string; error: MailboxTestError; code?: string };

export const IDLE_ROUTE_TEST: MailboxRouteTest = { kind: "idle" };

/** `test` as it reads beside the field now holding `text`: a test of an older text is not shown. */
export function routeTestFor(test: MailboxRouteTest, text: string): MailboxRouteTest {
  return test.kind !== "idle" && test.text === text ? test : IDLE_ROUTE_TEST;
}

/**
 * Tests the route pasted as `text` through `test` (the bridge's `testMailbox`); a malformed route
 * is never sent, and a test that cannot run reads as "unavailable".
 */
export async function testMailboxRouteText(
  text: string,
  test: (route: MailboxRoute) => Promise<MailboxTestResult> = testMailbox,
): Promise<MailboxRouteTest> {
  const parsed = parseMailboxRouteText(text);
  if (!parsed.ok) return { kind: "refused", text, error: parsed.error };
  try {
    const answer = await test(parsed.route);
    return answer.ok
      ? { kind: "connected", text, connectMs: answer.connectMs }
      : { kind: "failed", text, error: answer.error };
  } catch (error) {
    return { kind: "failed", text, error: "unavailable", code: commandErrorCode(error) };
  }
}
