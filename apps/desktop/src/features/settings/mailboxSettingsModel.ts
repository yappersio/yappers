import { parseMailboxSources, type MailboxCatalogSource } from "../../bridge/mailboxSettingsBridge";

/** Complete JSON configuration shares the native one-MiB input bound. */
export const MAX_MAILBOX_ROUTE_BYTES = 1024 * 1024;

/** Why a pasted custom route is not sent. */
export type MailboxRouteTextError = "empty" | "too_large" | "not_json" | "shape";

export type MailboxRouteText =
  | { ok: true; sources: MailboxCatalogSource[] }
  | { ok: false; error: MailboxRouteTextError };

/** Bounded exact sources; the native catalog verifies each signature against its configured pin. */
export function parseMailboxRouteText(text: string): MailboxRouteText {
  if (new TextEncoder().encode(text).length > MAX_MAILBOX_ROUTE_BYTES) {
    return { ok: false, error: "too_large" };
  }
  const trimmed = text.trim();
  if (trimmed === "") return { ok: false, error: "empty" };
  let value: unknown;
  try {
    value = JSON.parse(trimmed);
  } catch {
    return { ok: false, error: "not_json" };
  }
  try {
    const sources = parseMailboxSources(value, "Mailbox sources");
    return { ok: true, sources };
  } catch { return { ok: false, error: "shape" }; }
}
