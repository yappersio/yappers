import type {
  AppOpenIntent,
  OpenIntentParseError,
  ParseOpenIntentResult,
} from "./types";

export const OPEN_INTENT_MAX_URL_CHARS = 2_048;
const ACCOUNT_ID = /^[0-9a-f]{64}$/u;
const FRIEND_CODE =
  /^hub1-(?:[ybndrfg8ejkmcpqxot1uwisza345h769]{4}-){7}[ybndrfg8ejkmcpqxot1uwisza345h769]{3}$/u;
const CONTROL = /[\u0000-\u001f\u007f]/u;

export function parseOpenIntent(rawUrl: string): ParseOpenIntentResult {
  if (
    rawUrl.length === 0 ||
    rawUrl.length > OPEN_INTENT_MAX_URL_CHARS ||
    new TextEncoder().encode(rawUrl).byteLength > OPEN_INTENT_MAX_URL_CHARS
  ) {
    return failure("url-too-long");
  }
  if (!rawUrl.startsWith("iroh-hub://")) {
    return failure("invalid-scheme");
  }
  if (CONTROL.test(rawUrl) || hasMalformedPercent(rawUrl)) {
    return failure("invalid-encoding");
  }

  const rawWithoutScheme = rawUrl.slice("iroh-hub://".length);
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
    url = new URL(rawUrl);
  } catch {
    return failure("invalid-url");
  }
  if (
    url.protocol !== "iroh-hub:" ||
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

export function isFriendCode(value: string): boolean {
  return FRIEND_CODE.test(value);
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
      const code = query.get("code");
      if (query.size !== 1 || code === undefined || !FRIEND_CODE.test(code)) {
        return failure("invalid-query");
      }
      return { ok: true, intent: { kind: "add-friend", code } };
    }
    if (query.size !== 0) return failure("invalid-query");
    return accountIntent("open-person", path[0]!);
  }
  if (host === "messages") {
    if (path.length !== 1) return failure("invalid-path");
    if (query.size !== 0) return failure("invalid-query");
    return accountIntent("open-message", path[0]!);
  }
  if (
    host === "canvases" ||
    host === "spaces" ||
    host === "files" ||
    host === "audio" ||
    host === "streams"
  ) {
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
    if (key !== "code" || result.has(key) || CONTROL.test(value)) {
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
