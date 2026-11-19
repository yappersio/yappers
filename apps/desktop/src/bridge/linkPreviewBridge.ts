import { BridgeValidationError } from "./commandErrors";
// Link previews (test round 1): the Space join preview (T8) and the safe
// link image fetch (T16). Mirrors the Tauri commands in
// `src-tauri/src/link_preview_commands.rs`: `scoped_preview_join`, whose DTO
// lives in `state/join_preview.rs`, and `fetch_link_image`, whose bytes and
// refusals live in `link_image.rs`.
//
// A preview never rejects for what the link is. Every verdict is a status:
// `open` with its details; `alreadyMember`, with them when this device holds
// the Space; `expired`, `revoked`, `notForYou` (an invite for another
// account), `invalid` (no link, no code standing for one, or a Space or
// invite its device does not know), `unreachable` (nobody answered, or the
// network is down), `needsUpdate` (the link's device runs a build without
// previews) and `needsClick` (M-06: the link names a private address or a
// relay the user did not choose, so a preview nobody asked for dialed nothing;
// call again with `userAsked` once the user clicks "Load preview"). `hintedName` is the Space name the link's device signed
// into the link, there to show while the details are not known. It rejects
// only with the codes any command can (no ready account, no clock).
// Repeated previews are cheap: the backend keeps an answer for 30 s (5 s for
// `unreachable`) and reads joined and expired from local state every time,
// so a card can call it again to refresh its state.
//
// `fetchLinkImage` resolves with the image bytes and the type they show,
// always a PNG, JPEG, GIF or WebP. It rejects with `{ code }`:
// `link_image_invalid_url`, `link_image_private_address`,
// `link_image_too_many_redirects`, `link_image_too_large` (over 8 MiB),
// `link_image_not_an_image`, `link_image_http_status` or
// `link_image_unavailable` (DNS, connection, TLS or the 10 s timeout).

import { invoke } from "@tauri-apps/api/core";

import {
  assertClosedValue,
  assertOptionalScopedId,
  assertOptionalString,
  assertSafeCount,
  exactKeys,
  record,
  U32_MAX,
} from "./scopedValidation";

export const SCOPED_JOIN_PREVIEW_STATUSES = [
  "open",
  "alreadyMember",
  "expired",
  "revoked",
  "notForYou",
  "invalid",
  "unreachable",
  "needsUpdate",
  "needsClick",
] as const;

export type ScopedJoinPreviewStatus = (typeof SCOPED_JOIN_PREVIEW_STATUSES)[number];

const SCOPED_JOIN_LINK_KINDS = ["invite", "join"] as const;

/** `invite` for an invite link, which joins at once; else a join link's Space policy. */
export type ScopedJoinLinkKind = (typeof SCOPED_JOIN_LINK_KINDS)[number];

const SCOPED_JOIN_ADMISSIONS = ["invite", "approval", "open", "invite_only"] as const;

export type ScopedJoinAdmission = (typeof SCOPED_JOIN_ADMISSIONS)[number];

const SCOPED_JOIN_HISTORY_POLICIES = ["all", "fromGrant"] as const;

/** `all`: a joiner chooses a window; `fromGrant`: only what follows the join. */
export type ScopedJoinHistoryPolicy = (typeof SCOPED_JOIN_HISTORY_POLICIES)[number];

/** What a link joins, as the device it names (or this device, for a member) sees it. */
export interface ScopedJoinPreviewDetails {
  spaceName: string;
  memberCount: number;
  /** Null when the answering device does not read presence. */
  onlineCount: number | null;
  /** The invite's issuer, or for a join link the answering device's account, when named. */
  inviterName: string | null;
  admission: ScopedJoinAdmission;
  /** When the invite expires; null for a join link. */
  expiresAtMs: number | null;
  /** Null when the answering device did not say; the history line then shows. */
  historyPolicy: ScopedJoinHistoryPolicy | null;
}

/**
 * One preview (see the top of this file). The link fields are all null exactly when the input
 * stands for no link.
 */
export interface ScopedJoinPreview {
  status: ScopedJoinPreviewStatus;
  spaceId: string | null;
  linkKind: ScopedJoinLinkKind | null;
  /** The link's text: the input itself, or what the Space code stands for. */
  linkText: string | null;
  hintedName: string | null;
  details: ScopedJoinPreviewDetails | null;
}

export const LINK_IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"] as const;

export type LinkImageType = (typeof LINK_IMAGE_TYPES)[number];

export interface LinkImage {
  contentType: LinkImageType;
  bytes: ArrayBuffer;
}

export interface LinkMetadata {
  title: string | null;
  thumbnailUrl: string | null;
}

export const LINK_MEDIA_TYPES = ["video/mp4", "video/webm", "audio/mpeg", "audio/ogg"] as const;
export interface LinkMedia {
  contentType: (typeof LINK_MEDIA_TYPES)[number];
  bytes: ArrayBuffer;
}
export const LINK_MEDIA_MAX_BYTES = 32 * 1_048_576;

function validFetchUrl(url: string): void {
  if (typeof url !== "string" || url.length === 0 || url.length > LINK_IMAGE_URL_MAX_CHARS) {
    throw new BridgeValidationError("url is invalid");
  }
}

/** Provider metadata contains text and an image address, never remote HTML or iframe code. */
export async function fetchLinkMetadata(url: string): Promise<LinkMetadata> {
  validFetchUrl(url);
  const value = record(await invoke<unknown>("fetch_link_metadata", { url }), "Link metadata");
  exactKeys(value, ["title", "thumbnailUrl"], "Link metadata");
  const { title, thumbnailUrl } = value;
  assertOptionalString(title, "Link metadata title");
  assertOptionalString(thumbnailUrl, "Link metadata thumbnailUrl");
  if (title !== null && title.length > 512) throw new BridgeValidationError("Link metadata title is invalid");
  if (thumbnailUrl !== null) {
    validFetchUrl(thumbnailUrl);
    const imageUrl = new URL(thumbnailUrl);
    if (!["http:", "https:"].includes(imageUrl.protocol) || imageUrl.username || imageUrl.password) {
      throw new BridgeValidationError("Link metadata thumbnailUrl is invalid");
    }
  }
  return { title, thumbnailUrl };
}

/** Called only on Play. The backend enforces the cap before and while reading remote bytes. */
export async function fetchLinkMedia(url: string): Promise<LinkMedia> {
  validFetchUrl(url);
  const value = await invoke<unknown>("fetch_link_media", { url });
  if (!(value instanceof ArrayBuffer) || value.byteLength < 1) {
    throw new BridgeValidationError("Link media response is invalid");
  }
  const typeLength = new Uint8Array(value, 0, 1)[0] ?? 0;
  const size = value.byteLength - 1 - typeLength;
  if (typeLength === 0 || size <= 0 || size > LINK_MEDIA_MAX_BYTES) {
    throw new BridgeValidationError("Link media response is invalid");
  }
  const contentType = String.fromCharCode(...new Uint8Array(value, 1, typeLength));
  assertClosedValue(contentType, LINK_MEDIA_TYPES, "Link media content type");
  return { contentType, bytes: value.slice(1 + typeLength) };
}

/** `LINK_IMAGE_MAX_URL_BYTES` in `link_image.rs`: a longer URL is refused before any call. */
const LINK_IMAGE_URL_MAX_CHARS = 4_096;

function parseDetails(value: unknown): ScopedJoinPreviewDetails {
  const details = record(value, "Scoped join preview details");
  exactKeys(
    details,
    ["spaceName", "memberCount", "onlineCount", "inviterName", "admission", "expiresAtMs", "historyPolicy"],
    "Scoped join preview details",
  );
  const { spaceName, memberCount, onlineCount, inviterName, admission, expiresAtMs, historyPolicy } = details;
  // An unnamed group answers with an empty name.
  if (typeof spaceName !== "string") throw new BridgeValidationError("Scoped join preview spaceName is invalid");
  assertSafeCount(memberCount, "Scoped join preview memberCount", U32_MAX);
  if (onlineCount !== null) {
    assertSafeCount(onlineCount, "Scoped join preview onlineCount", memberCount);
  }
  assertOptionalString(inviterName, "Scoped join preview inviterName");
  assertClosedValue(admission, SCOPED_JOIN_ADMISSIONS, "Scoped join preview admission");
  if (expiresAtMs !== null) assertSafeCount(expiresAtMs, "Scoped join preview expiresAtMs");
  if (historyPolicy !== null) {
    assertClosedValue(historyPolicy, SCOPED_JOIN_HISTORY_POLICIES, "Scoped join preview historyPolicy");
  }
  return { spaceName, memberCount, onlineCount, inviterName, admission, expiresAtMs, historyPolicy };
}

function parseScopedJoinPreview(value: unknown): ScopedJoinPreview {
  const preview = record(value, "Scoped join preview");
  exactKeys(
    preview,
    ["status", "spaceId", "linkKind", "linkText", "hintedName", "details"],
    "Scoped join preview",
  );
  const { status, spaceId, linkKind, linkText, hintedName } = preview;
  assertClosedValue(status, SCOPED_JOIN_PREVIEW_STATUSES, "Scoped join preview status");
  assertOptionalScopedId(spaceId, "Scoped join preview spaceId");
  if (linkKind !== null) {
    assertClosedValue(linkKind, SCOPED_JOIN_LINK_KINDS, "Scoped join preview linkKind");
  }
  assertOptionalString(linkText, "Scoped join preview linkText");
  assertOptionalString(hintedName, "Scoped join preview hintedName");
  const linked = spaceId !== null;
  if ((linkKind !== null) !== linked || (linkText !== null) !== linked) {
    throw new BridgeValidationError("Scoped join preview link is invalid");
  }
  if (!linked && hintedName !== null) {
    throw new BridgeValidationError("Scoped join preview hintedName is invalid");
  }
  const details = preview.details === null ? null : parseDetails(preview.details);
  const withDetails = status === "open" || status === "alreadyMember";
  if ((status === "open" && details === null) || (!withDetails && details !== null)) {
    throw new BridgeValidationError("Scoped join preview details are invalid");
  }
  return { status, spaceId, linkKind, linkText, hintedName, details };
}

/**
 * The raw bytes `fetch_link_image` answers with: one byte of the content
 * type's length, the content type in ASCII, then the image. A JSON value, a
 * typed-array view or a string means the command did not answer with bytes.
 */
function parseLinkImage(value: unknown): LinkImage {
  if (!(value instanceof ArrayBuffer) || value.byteLength < 1) {
    throw new BridgeValidationError("Link image response is invalid");
  }
  const typeLength = new Uint8Array(value, 0, 1)[0] ?? 0;
  if (value.byteLength < 1 + typeLength) {
    throw new BridgeValidationError("Link image response is invalid");
  }
  const contentType = String.fromCharCode(...new Uint8Array(value, 1, typeLength));
  assertClosedValue(contentType, LINK_IMAGE_TYPES, "Link image content type");
  return { contentType, bytes: value.slice(1 + typeLength) };
}

/**
 * Previews an invite link, a join link or a Space code, as typed (see the top of this file).
 * `userAsked` is true only for a preview the user asked for (a "Load preview" click on a
 * `needsClick` card); a card showing itself leaves it false.
 */
export async function scopedPreviewJoin(
  linkOrCode: string,
  userAsked = false,
): Promise<ScopedJoinPreview> {
  if (typeof linkOrCode !== "string") throw new BridgeValidationError("linkOrCode is invalid");
  if (typeof userAsked !== "boolean") throw new BridgeValidationError("userAsked is invalid");
  return invoke<unknown>("scoped_preview_join", { linkOrCode, userAsked }).then(
    parseScopedJoinPreview,
  );
}

/**
 * The image an http or https link points at, fetched by the backend under its
 * rules (see the top of this file), for an embed or a video's thumbnail: the
 * webview never loads the remote URL itself. Show it through a blob URL made
 * from `bytes` with `contentType`.
 */
export async function fetchLinkImage(url: string, signal?: AbortSignal): Promise<LinkImage> {
  if (typeof url !== "string" || url.length === 0 || url.length > LINK_IMAGE_URL_MAX_CHARS) {
    throw new BridgeValidationError("url is invalid");
  }
  if (signal === undefined) {
    return invoke<unknown>("fetch_link_image", { url }).then(parseLinkImage);
  }
  if (signal.aborted) throw { code: "link_image_unavailable" };
  const requestId = crypto.randomUUID();
  const cancel = () => { void invoke("cancel_link_image", { requestId }).catch(() => {}); };
  signal.addEventListener("abort", cancel, { once: true });
  try {
    return await invoke<unknown>("fetch_link_image", { url, requestId }).then(parseLinkImage);
  } finally {
    signal.removeEventListener("abort", cancel);
  }
}

/**
 * The host's link preview setting (M10): `previews` is the choice in effect
 * (explicit, else on in Standard and off in Private), `choice` the explicit one,
 * and `allowed` whether the host fetches at all (never in Private mode). Every
 * link fetch above rejects with `link_previews_off` while `allowed` is false,
 * and with `link_preview_rate_limited` past the host's fetch budget.
 */
export interface LinkPreviewsSetting {
  previews: boolean;
  choice: boolean | null;
  allowed: boolean;
}

function parseLinkPreviewsSetting(value: unknown): LinkPreviewsSetting {
  const object = record(value, "link previews");
  exactKeys(object, ["previews", "choice", "allowed"], "link previews");
  const { previews, choice, allowed } = object;
  if (typeof previews !== "boolean" || typeof allowed !== "boolean" ||
      (choice !== null && typeof choice !== "boolean")) {
    throw new BridgeValidationError("link previews is invalid");
  }
  return { previews, choice, allowed };
}

export async function linkPreviewsGet(): Promise<LinkPreviewsSetting> {
  return parseLinkPreviewsSetting(await invoke<unknown>("link_previews_get"));
}

export async function linkPreviewsSet(enabled: boolean): Promise<LinkPreviewsSetting> {
  return parseLinkPreviewsSetting(await invoke<unknown>("link_previews_set", { enabled }));
}
