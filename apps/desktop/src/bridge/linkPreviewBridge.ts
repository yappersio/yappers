import { BridgeValidationError } from "./commandErrors";
// Link previews. The Space join preview (T8) mirrors `scoped_preview_join` in
// `src-tauri/src/link_preview_commands.rs`, whose DTO lives in `state/join_preview.rs`. The
// link preview of a message (the Signal model) is built once by the SENDER, through the mailbox
// servers and never the site, and embedded in the message: a reader fetches nothing for a link.
// `linkPreviewPrepare` asks the host to build the preview of a link being typed so the send finds
// it ready; the message DTOs carry the result as `linkPreview` (`LinkPreview` in
// `scopedMessageDto.ts`).
//
// A join preview never rejects for what the link is. Every verdict is a status:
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
 * Previews an invite link, a join link or a Space code, as typed (see the top of this file).
 * `userAsked` is true only for a preview the user asked for (a "Load preview" click on a
 * `needsClick` card); a card showing itself leaves it false. `fromFriend` names the accepted friend
 * who sent the link in a direct message: a card showing itself then looks at a link that one of
 * that friend's own devices answers, through the route direct messages already take to it.
 */
export async function scopedPreviewJoin(
  linkOrCode: string,
  userAsked = false,
  fromFriend: string | null = null,
): Promise<ScopedJoinPreview> {
  if (typeof linkOrCode !== "string") throw new BridgeValidationError("linkOrCode is invalid");
  if (typeof userAsked !== "boolean") throw new BridgeValidationError("userAsked is invalid");
  assertOptionalScopedId(fromFriend, "fromFriend");
  return invoke<unknown>("scoped_preview_join", { linkOrCode, userAsked, fromFriend }).then(
    parseScopedJoinPreview,
  );
}

/**
 * The host's link preview setting (M10): `previews` is the choice in effect (explicit, else on
 * in Standard and off in Private): links the reader sends get a preview AND the previews others
 * embed show. `choice` is the explicit one; `allowed` is whether this device builds previews now
 * (never in Private mode). Showing a received preview fetches nothing, so Private mode does not
 * hide it.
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

/**
 * Asks the host to build the preview of a link being typed, so the send finds it ready. It never
 * rejects for what the link is; a caller ignores the result and the errors.
 */
export async function linkPreviewPrepare(url: string): Promise<void> {
  if (typeof url !== "string" || url.length === 0) throw new BridgeValidationError("url is invalid");
  await invoke<unknown>("link_preview_prepare", { url });
}
