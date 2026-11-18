// Deterministic ids, cursors and times for the preview fixtures. Every id is
// derived from a readable label, so the same label names the same Space,
// channel, account or operation in every run and every screenshot, and every
// timestamp derives from one fixed base time.

/** The preview world's one account slot; equal to `PREVIEW_SLOT` in `src/shared/storage/scopedStorage.ts`. */
export const PREVIEW_SLOT = "7072657669657701";

/** `key` in the preview account's part of browser storage (`a.<slot>.<key>`). */
export function previewAccountKey(key) {
  return `a.${PREVIEW_SLOT}.${key}`;
}

/** The preview's "now": the clock the preview installs starts here (see `install-preview.mjs`). */
export const BASE_TIME_MS = 1_784_900_900_000;

export function minutesAgo(minutes) {
  return BASE_TIME_MS - Math.round(minutes * 60_000);
}

function fnv1a(text) {
  let hash = 0x811c9dc5;
  for (const character of text) {
    hash ^= character.codePointAt(0);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash >>> 0;
}

/** A 64-char lowercase hex id (the scoped wire encoding of a 32-byte id) derived from `label`. */
export function hexId(label) {
  let id = "";
  for (let part = 0; part < 8; part += 1) {
    id += fnv1a(`${label}/${part}`).toString(16).padStart(8, "0");
  }
  return id;
}

/** An opaque even-length hex cursor naming an offset into a newest-first list. */
export function hexCursor(offset) {
  return offset.toString(16).padStart(8, "0");
}

/** The offset `hexCursor` wrote, or `null` for anything it did not write. */
export function parseHexCursor(cursor) {
  if (typeof cursor !== "string" || !/^[0-9a-f]{8}$/u.test(cursor)) return null;
  return Number.parseInt(cursor, 16);
}

function bytesFromHex(hex) {
  const bytes = [];
  for (let index = 0; index < hex.length; index += 2) {
    bytes.push(Number.parseInt(hex.slice(index, index + 2), 16));
  }
  return bytes;
}

/** Canonical unpadded base64url of the bytes a hex id encodes. */
export function base64UrlFromHex(hex) {
  return btoa(String.fromCharCode(...bytesFromHex(hex)))
    .replace(/\+/gu, "-")
    .replace(/\//gu, "_")
    .replace(/=+$/u, "");
}

/** The hex id `base64UrlFromHex` encoded, or `null` when `text` is not one. */
export function hexFromBase64Url(text) {
  if (!/^[A-Za-z0-9_-]{43}$/u.test(text)) return null;
  let binary;
  try {
    binary = atob(`${text.replace(/-/gu, "+").replace(/_/gu, "/")}=`);
  } catch {
    return null;
  }
  if (binary.length !== 32) return null;
  return Array.from(binary, (character) =>
    character.charCodeAt(0).toString(16).padStart(2, "0"),
  ).join("");
}

// Readable id labels, shared by the fixtures and by `previewIds` (index.mjs)
// so tests and the capture script name the same entities the fixtures do.

export function accountId(personKey) {
  return hexId(`account:${personKey}`);
}

export function deviceId(personKey) {
  return hexId(`device:${personKey}`);
}

export function spaceId(spaceKey) {
  return hexId(`space:${spaceKey}`);
}

export function channelId(spaceKey, channelKey) {
  return hexId(`channel:${spaceKey}:${channelKey}`);
}

export function categoryId(spaceKey, categoryKey) {
  return hexId(`category:${spaceKey}:${categoryKey}`);
}

export function roleId(spaceKey, roleKey) {
  return hexId(`role:${spaceKey}:${roleKey}`);
}

export function membershipId(spaceKey, personKey) {
  return hexId(`membership:${spaceKey}:${personKey}`);
}
