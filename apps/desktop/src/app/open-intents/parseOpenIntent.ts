import { parseInviteInput, shareCodeFromLink } from "../../features/shortCodes/shortCode";
import type {
  AppOpenIntent,
  OpenIntentParseError,
  ParseOpenIntentResult,
} from "./types";

export const OPEN_INTENT_MAX_URL_CHARS = 4_096;
/**
 * `spaces/join`'s own `link` query value can carry a targeted invite link up
 * to `hub_app::scoped_invite_link::SCOPED_INVITE_LINK_VISIBLE_CHARS` (8,192
 * chars, mirrored as `SCOPED_INVITE_LINK_MAX_CHARS` in
 * `scopedInvitesBridge.ts`) -- well past `OPEN_INTENT_MAX_URL_CHARS` above.
 * Rather than raise that shared prefilter for every route, only a URL
 * literally starting with this route's own fixed, unparsed prefix gets this
 * wider cap; every other route (including every other `spaces/...` path)
 * keeps exactly the bound it had.
 */
export const SPACES_JOIN_OPEN_INTENT_MAX_URL_CHARS = 9_000;
const SPACES_JOIN_URL_PREFIX = "yappers://spaces/join?link=";

const ACCOUNT_ID = /^[0-9a-f]{64}$/u;
// 2,105 discovery bytes plus family/checksum, as FRIEND_INVITE_BINARY_BYTES in hub-core.
const FRIEND_INVITE = /^hubfriend1:[A-Za-z0-9_-]{1,2814}$/u;
const CONTROL = /[\u0000-\u001f\u007f]/u;

/**
 * `hub_app::SCOPED_INVITE_LINK_PREFIX`/`SCOPED_JOIN_LINK_PREFIX`
 * (`crates/hub-app/src/scoped_invite_link.rs`/`scoped_join_link.rs`),
 * mirrored the same way `scopedLinkRedemption.ts`'s own top-of-file doc
 * explains for its identical private copy: a cheap prefix/charset/length
 * filter, not a decode -- the backend's own parser is the only real
 * authority over the ticket itself. `classifyScopedSpaceLink` is this app's
 * one shared recognizer for both link kinds: used below to validate the
 * `spaces/join` deep link's `link` query value, and reused as-is (via this
 * same export) by the DM timeline's own invitation-card detector in
 * `messagePresentation.ts`, so a message body and a deep link are recognized
 * by exactly the same rule.
 */
export type ScopedSpaceLinkKind = "invite" | "join";
const SCOPED_SPACE_LINK_BODY = /^[A-Za-z0-9_-]+$/u;
const SCOPED_INVITE_LINK_PREFIX = "yapinvite1:";
const SCOPED_INVITE_LINK_MAX_CHARS = 8_192;
const SCOPED_JOIN_LINK_PREFIX = "yapjoin1:";
/**
 * `hub_app::scoped_join_link::SCOPED_JOIN_LINK_VISIBLE_CHARS`: a join link
 * carries its link's record id and key (6e E1), its device's direct addresses
 * and relay URLs (ADR 0055 plan slice S17b) and the Space name that device
 * signed (test round 1, T8), so its longest possible text is 5,941 chars,
 * prefix included.
 */
const SCOPED_JOIN_LINK_MAX_CHARS = 5_941;

export function classifyScopedSpaceLink(value: string): ScopedSpaceLinkKind | null {
  if (value.startsWith(SCOPED_INVITE_LINK_PREFIX)) {
    return value.length <= SCOPED_INVITE_LINK_MAX_CHARS &&
      SCOPED_SPACE_LINK_BODY.test(value.slice(SCOPED_INVITE_LINK_PREFIX.length))
      ? "invite"
      : null;
  }
  if (value.startsWith(SCOPED_JOIN_LINK_PREFIX)) {
    return value.length <= SCOPED_JOIN_LINK_MAX_CHARS &&
      SCOPED_SPACE_LINK_BODY.test(value.slice(SCOPED_JOIN_LINK_PREFIX.length))
      ? "join"
      : null;
  }
  return null;
}

export function parseOpenIntent(rawUrl: string): ParseOpenIntentResult {
  const maxUrlChars = rawUrl.startsWith(SPACES_JOIN_URL_PREFIX)
    ? SPACES_JOIN_OPEN_INTENT_MAX_URL_CHARS
    : OPEN_INTENT_MAX_URL_CHARS;
  if (
    rawUrl.length === 0 ||
    rawUrl.length > maxUrlChars ||
    new TextEncoder().encode(rawUrl).byteLength > maxUrlChars
  ) {
    return failure("url-too-long");
  }
  if (!rawUrl.startsWith("yappers://")) {
    return failure("invalid-scheme");
  }
  if (CONTROL.test(rawUrl) || hasMalformedPercent(rawUrl)) {
    return failure("invalid-encoding");
  }

  const rawWithoutScheme = rawUrl.slice("yappers://".length);
  const rawAuthority = rawWithoutScheme.split(/[/?#]/u, 1)[0]!;
  const rawPathAndQuery = rawWithoutScheme.split("#", 1)[0]!;
  const rawPath = rawPathAndQuery.split("?", 1)[0]!;
  const rawSegments = rawPath.split("/").slice(1);
  if (
    rawSegments.some((segment) => segment.length === 0) &&
    !(rawSegments.length === 1 && rawSegments[0] === "")
  ) {
    return failure("invalid-path");
  }
  const decodedSegments = decodeSegments(rawSegments);
  if (
    decodedSegments === null ||
    decodedSegments.some(
      (segment) =>
        segment === "." ||
        segment === ".." ||
        segment.includes("/") ||
        segment.includes("\\") ||
        CONTROL.test(segment),
    )
  ) {
    return failure("invalid-path");
  }

  let url: URL;
  try {
    // Android WebView can treat the registered app scheme as opaque (empty
    // hostname and a //authority/path pathname). The fixed scheme was already
    // validated above. Parse its remainder with a hierarchical surrogate;
    // every raw authority/path/query check below still rejects normalization
    // tricks, credentials, ports and fragments. Never fetch the surrogate.
    url = new URL(`https://${rawWithoutScheme}`);
  } catch {
    return failure("invalid-url");
  }
  if (
    url.protocol !== "https:" ||
    url.username !== "" ||
    url.password !== "" ||
    url.port !== "" ||
    url.hash !== ""
  ) {
    return failure("invalid-authority");
  }
  if (rawUrl.includes("?") && [...url.searchParams].length === 0) {
    return failure("invalid-query");
  }
  if (
    rawAuthority !== url.hostname ||
    url.hostname !== url.hostname.toLocaleLowerCase("en")
  ) {
    return failure("invalid-authority");
  }

  const path = decodePath(url.pathname);
  if (path === null) return failure("invalid-encoding");
  const segments = path.split("/").filter((segment) => segment.length > 0);
  if (
    segments.length > 1 ||
    segments.some(
      (segment) =>
        segment === "." ||
        segment === ".." ||
        segment.includes("/") ||
        segment.includes("\\") ||
        CONTROL.test(segment),
    )
  ) {
    return failure("invalid-path");
  }

  const query = readQuery(url);
  if (!query.ok) return failure(query.error);
  return routeIntent(url.hostname, segments, query.entries);
}

export function isFriendInvite(value: string): boolean {
  return FRIEND_INVITE.test(value);
}

/**
 * What Add person opens with for `value` (pure): the long friend invite as it
 * stands, or a short code or lookup code in its canonical form, with a
 * `yapp.contact/#` wrapper stripped first; null when the value is no friend
 * code or invite. The dialog's own look-up runs for the codes.
 */
export function addFriendInvite(value: string): string | null {
  const raw = shareCodeFromLink(value) ?? value;
  if (FRIEND_INVITE.test(raw)) return raw;
  const input = parseInviteInput(raw);
  return input.kind === "code" ? input.code : null;
}

function routeIntent(
  host: string,
  path: readonly string[],
  query: ReadonlyMap<string, string>,
): ParseOpenIntentResult {
  if (host === "devices" || host === "activity") {
    if (path.length !== 0 || query.size !== 0) {
      return failure(path.length === 0 ? "invalid-query" : "invalid-path");
    }
    return {
      ok: true,
      intent: { kind: "navigate", route: { kind: host } },
    };
  }
  if (host === "people") {
    if (path.length !== 1) return failure("invalid-path");
    if (path[0] === "add") {
      const value = query.get("invite");
      const invite = value === undefined ? null : addFriendInvite(value);
      if (query.size !== 1 || invite === null) {
        return failure("invalid-query");
      }
      return { ok: true, intent: { kind: "add-friend", invite } };
    }
    if (query.size !== 0) return failure("invalid-query");
    return accountIntent("open-person", path[0]!);
  }
  if (host === "messages") {
    if (path.length !== 1) return failure("invalid-path");
    if (query.size !== 0) return failure("invalid-query");
    return accountIntent("open-message", path[0]!);
  }
  if (host === "spaces") {
    if (path.length === 1 && path[0] === "join") {
      const value = query.get("link");
      const link = value === undefined ? null : (shareCodeFromLink(value) ?? value);
      if (query.size !== 1 || link === null || classifyScopedSpaceLink(link) === null) {
        return failure("invalid-query");
      }
      return { ok: true, intent: { kind: "join-space", link } };
    }
    return failure("unsupported-destination");
  }
  if (host === "files" || host === "audio" || host === "streams") {
    return failure("unsupported-destination");
  }
  return failure("invalid-authority");
}

function accountIntent(
  kind: "open-person" | "open-message",
  accountId: string,
): ParseOpenIntentResult {
  return ACCOUNT_ID.test(accountId)
    ? { ok: true, intent: { kind, accountId } as AppOpenIntent }
    : failure("invalid-id");
}

function readQuery(
  url: URL,
):
  | { ok: true; entries: ReadonlyMap<string, string> }
  | { ok: false; error: OpenIntentParseError } {
  const entries = [...url.searchParams.entries()];
  if (entries.length > 1) return { ok: false, error: "invalid-query" };
  const result = new Map<string, string>();
  for (const [key, value] of entries) {
    if (
      (key !== "invite" && key !== "link") ||
      result.has(key) ||
      CONTROL.test(value)
    ) {
      return { ok: false, error: "invalid-query" };
    }
    result.set(key, value);
  }
  return { ok: true, entries: result };
}

function decodePath(pathname: string): string | null {
  try {
    return decodeURIComponent(pathname);
  } catch {
    return null;
  }
}

function decodeSegments(segments: readonly string[]): string[] | null {
  try {
    return segments.map((segment) => decodeURIComponent(segment));
  } catch {
    return null;
  }
}

function hasMalformedPercent(value: string): boolean {
  for (let index = value.indexOf("%"); index >= 0; index = value.indexOf("%", index + 1)) {
    if (!/^[0-9a-fA-F]{2}$/u.test(value.slice(index + 1, index + 3))) {
      return true;
    }
  }
  return false;
}

function failure(error: OpenIntentParseError): ParseOpenIntentResult {
  return { ok: false, error };
}
