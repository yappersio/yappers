import {
  parseConversationPage,
  parseConversationAround,
  parsePinnedConversationPage,
} from "./conversationDto";
import {
  parseAppSnapshot, parseAccountBackupResponse, parseApprovedPairing, parsePacketDelivery,
  parseDeviceRevoke, parseDevicesRemove, ACCOUNT_RESTORE_REASONS,
} from "./snapshotDto";
import { suppressInboxChange } from "../state/inboxLocalChanges";
import type { ContactSnapshot } from "./contactsBridge";
export type {
  ContactSnapshot,
  ContactProfileSnapshot,
  FriendControlResponse,
} from "./contactsBridge";
export {
  prepareFriendInvite,
  requestFriend,
  acceptContact,
  ignoreContact,
  blockContact,
  unblockContact,
  removeFriend,
} from "./contactsBridge";

import { encodeBase64 } from "./base64";
import { BridgeValidationError } from "./commandErrors";
import {
  assertBoolean, assertClosedValue, assertGeneration, assertNonEmptyString, assertOptionalScopedId,
  assertOptionalString, assertSafeCount, assertScopedId,
} from "./scopedValidation";
import { assertNativeCounter } from "./sessionBinding";
import { invoke } from "@tauri-apps/api/core";
import { whenAccountsBound } from "../app/bootstrap/accountBoot";
import type { Locale } from "../i18n/locale";

export function recoveryWordsAvailable(): Promise<boolean> {
  return invoke<boolean>("recovery_words_available");
}

/**
 * M1: the host confirms a reveal itself (the app password, the platform prompt, or a native
 * dialog in `language`); the webview cannot. `recovery_confirmation_required`: the person
 * declined; `recovery_password_required`: this platform needs an app password first.
 */
export function revealRecoveryWords(password?: string, language: Locale = "en"): Promise<string[]> {
  return invoke<string[]>("reveal_recovery_words", { password: password ?? null, language });
}
import { listen } from "@tauri-apps/api/event";
import type { NativeSessionBinding } from "./sessionBinding";
import {
  parseContentResourceSettings,
  validateContentResourceInput,
} from "./contentResourceBridge";

/** Subscribe before the initial read so a finishing compaction cannot leave a stale phase. */
export function observeStartupPhase(onPhase: (optimizing: boolean) => void): () => void {
  let disposed = false,
    events = 0;
  let unlisten: (() => void) | undefined;
  const accept = (value: unknown) => {
    if (!disposed && (value === null || value === "optimizing_storage")) {
      onPhase(value === "optimizing_storage");
    }
  };
  void (async () => {
    const stop = await listen<unknown>("startup-phase", ({ payload }) => {
      events++;
      accept(payload);
    });
    if (disposed) {
      stop();
      return;
    }
    unlisten = stop;
    const beforeRead = events;
    const phase = await invoke<unknown>("get_startup_phase");
    if (events === beforeRead) accept(phase);
  })().catch(() => {
    /* Keep the ordinary opening screen when IPC is unavailable. */
  });
  return () => {
    disposed = true;
    unlisten?.();
  };
}

/** Local restore progress; credentials and recovered history never cross this DTO. */
export interface AccountRestoreStatus {
  phase: "pending" | "fetching_history" | "authorizing_device" | "activating" | "incomplete";
  reason: (typeof ACCOUNT_RESTORE_REASONS)[number] | null;
  /** True only while the native retry owner for this exact attempt is alive. */
  retrying: boolean;
  /** #179: "Start empty" was chosen; the app opens once this device is authorized. */
  startEmpty?: boolean;
  binding: {
    accountId: string;
    localDeviceId: string;
    localDeviceGeneration: number;
    sessionId: string;
    networkGeneration: string;
    attemptGeneration: string;
  };
}

/** A ready account whose mailbox part still catches up after a restore handoff. */
export interface MailboxRecovery {
  retrying: boolean;
  /** Why it is incomplete, as the restore status names it. */
  reason: (typeof ACCOUNT_RESTORE_REASONS)[number] | null;
}

export interface PairingApprovalSnapshot {
  sessionId: string;
  /** The four words to read, for a scanned code; null while the person picks instead. */
  words: [string, string, string, string] | null;
  /**
   * D2/HUNT-pairing-1: for a code this device showed, the four words and three decoys in the
   * host's shuffled order; null for a scanned code. The host alone knows which four are right.
   */
  candidates: [string, string, string, string, string, string, string] | null;
  accountId: string;
  displayName: string | null;
  expiresAtMs: number;
  confirmed: boolean;
}

/** #79: the `hubjoin:` code this existing device shows and its claim state. */
export interface PairingInvitationSnapshot {
  sessionId: string;
  state: "shown" | "connecting" | "approved" | "failed";
  pairingCode: string | null;
  /** UX-2: the `XXXXX-XXXXX` short code standing for `pairingCode` while it is shown, or null. */
  shortCode: string | null;
  expiresAtMs: number;
  errorCode: string | null;
}

export type AccountSnapshot =
  | { state: "uninitialized"; pairing: JoinerPairingSnapshot | null }
  | {
      state: "ready";
      accountId: string;
      deviceId: string;
      deviceGeneration: number;
      profile: ProfileSnapshot | null;
      friendInvite: string | null;
      contacts: ContactSnapshot[];
      devices: DeviceListSnapshot;
      isAdmin: boolean;
      backupPending: boolean;
      /** Incomplete hosted recovery; local account actions remain available. */
      mailboxRecovery?: MailboxRecovery | null;
      /** T49: the words this approving device is comparing, or null. */
      pairingApproval?: PairingApprovalSnapshot | null;
      /** #182: when this device was restored from the words, for the history hint. */
      restoredAtMs?: number | null;
      /** #79: the `hubjoin:` code this device shows, or null. */
      pairingInvitation?: PairingInvitationSnapshot | null;
    }
  | {
      state: "recovery_required";
      accountId: string | null;
      deviceId: string | null;
      deviceGeneration: number | null;
      backupPending: boolean;
      restoreStatus?: AccountRestoreStatus | null;
    };

export type JoinerPairingSnapshot = { session_id: string } & (
  | {
      state: "waiting";
      pairing_code: string;
      /** UX-2: the `XXXXX-XXXXX` short code standing for `pairing_code`, or null. */
      short_code: string | null;
      expires_at_ms: number;
      replaced_previous_session: boolean;
    }
  | {
      state: "comparing";
      words: [string, string, string, string];
      approver_account_id: string;
      approver_display_name: string | null;
      expires_at_ms: number;
      confirmed: boolean;
    }
  | { state: "connecting" }
  | { state: "catching_up" }
  | { state: "installing" }
  | { state: "cancelling" }
  | {
      state: "recovery";
      history_unavailable: boolean;
      bootstrap_pending: boolean;
      reason: PairingFailure;
    }
  | {
      state: "discard_required";
      discard_started: boolean;
      reason: PairingFailure;
    }
  | { state: "failed"; reason: PairingFailure }
);

export type PairingFailure =
  | "timed_out"
  | "source_unavailable"
  | "device_limit"
  | "words_mismatch"
  | "words_rejected"
  | "keystore_unavailable"
  | "words_timed_out"
  | "invitation_ended"
  | "invitation_expired"
  | "invitation_unreachable"
  | "interrupted"
  | "withdrawn"
  | "sync_refused"
  | "failed";

export interface ProfileSnapshot {
  displayName: string;
  about: string | null;
  status: string | null;
  hasAvatar: boolean;
  /** R4-C-02: the photo's hash (hex), what its read is keyed by; `null` without a photo. */
  photoHash: string | null;
  /** C25: the built-in backdrop key the profile names as its banner; none shows the default. */
  banner: string | null;
  /** The account declares itself automated (a bot). */
  automated: boolean;
  /** An AI model operates the bot (docs/design/bot-mcp.md 5.8); absent means no. */
  aiOperated?: boolean;
  revision: number;
  /** Whether friends may poke this account; absent means off. */
  acceptsPokes?: boolean;
}

export interface DeviceListSnapshot {
  manifestId: string;
  items: DeviceSnapshot[];
}

export interface DeviceSnapshot {
  deviceId: string;
  deviceGeneration: number;
  status: "active" | "pending" | "revoked" | "conflict" | "inactive";
  isLocal: boolean;
  irohEndpointId: string | null;
  // The four below are what this machine knows of the device beyond the account's own records
  // (`src-tauri/src/state/device_book.rs`); `null` where it does not know.
  /** The host name of the machine: this device's own, as another device's is on its own machine. */
  name: string | null;
  /** The operating system as Rust names it ("windows", "macos", "linux"): this device's own. */
  platform: string | null;
  /** When this machine saw the device join the account. */
  addedAtMs: number | null;
  /** The last time the device was seen active: now, for this device; another's from its signed declarations. */
  lastActiveAtMs: number | null;
  /** #34: another device not seen for 14 days, unless "I still use it". */
  unused: boolean;
  /** #84: on a restored device, another device not seen since this restore; only the restore step uses it. */
  unseenSinceRestore: boolean;
  /** #34: another device not seen for 30 days: this device stops dialing it until it returns. */
  inactive: boolean;
  /**
   * #180: a removal this device runs in the background: `removing` (friends re-sync before it is
   * signed), `publishing` (signed here, going out to the network) or `failed`; null otherwise.
   */
  removal?: "removing" | "publishing" | "failed" | null;
}

export interface AppSnapshot {
  revision: number;
  backend: {
    storeOpen: boolean;
    schemaVersion: number;
    supportedSchemaVersion: number;
    contentStorageDegraded: boolean;
    network: {
      state: "unconfigured" | "waiting_for_account" | "starting" | "ready" | "error" | "stopped";
    };
  };
  account: AccountSnapshot;
}

export interface BackendCommandError {
  code: string;
}

export interface AccountBackupResponse {
  snapshot: AppSnapshot;
  verificationPositions: [number, number, number];
  backupWords: string;
}

export interface ApprovedPairingResponse {
  snapshot: AppSnapshot;
  pairedDeviceId: string;
  pairedDeviceGeneration: number;
}

export interface DeviceRevokeResponse {
  revision: number;
  snapshot: AppSnapshot | null;
  deviceId: string;
  deviceGeneration: number;
  manifestId: string;
  frozenSeq: number;
  viewRefreshDegraded: boolean;
  networkRefreshFailed: boolean;
  snapshotRefreshFailed: boolean;
}

export interface PacketDeliveryResponse {
  revision: number;
  snapshot: AppSnapshot | null;
  accountId: string;
  peerAccountId: string;
  deliveryId: string;
  packetId: string;
  deliveryPath: "direct_receipt" | "mailbox_submitted" | "deferred";
  receiptVerified: boolean;
  outboxPending: boolean;
  deliveryStateDegraded: boolean;
  snapshotRefreshFailed: boolean;
}

export type ActivityDeliveryReason =
  | "queued"
  | "confirmation_pending"
  | "confirmation_unverified"
  | "peer_unreachable"
  | "peer_needs_update"
  | "local_failure"
  | "delivery_stopped"
  | "local_receipt_missing"
  | "local_delivery_missing"
  | "cancelled"
  | "expired"
  | "none";
export interface ActivityDeliveryIssue {
  reason: ActivityDeliveryReason;
  source: "local_state" | "current_attempt" | "unknown";
  retryAvailable: boolean;
  cancelAvailable: boolean;
  needsUserAction: boolean;
  recovery: "wait" | "retry" | "open_conversation" | "check_other_device" | "none";
}
export interface DeliveryRetryOutcome {
  outcome: "delivered" | "still_waiting" | "mailbox_queued" | "not_attempted" | "unavailable";
  attemptedAtMs: number | null;
  completedAtMs: number;
  reason: ActivityDeliveryReason;
  failureStage:
    | "route_authority"
    | "peer_lacks_protocol"
    | "connect"
    | "stream"
    | "frame"
    | "resource"
    | "timeout"
    | "receipt_settlement"
    | null;
  failureCode: number | null;
}
export interface ActivityItemSnapshot {
  deliveryId: string;
  packetId: string;
  localDeviceId: string;
  localDeviceGeneration: number;
  direction: "incoming" | "outgoing";
  peerAccountId: string;
  deliveryRevision: number;
  packetKind: "generic" | "friend_decision";
  contentType: string;
  byteCount: number;
  createdAtMs: number;
  state:
    | "sent"
    | "pending"
    | "retrying"
    | "received"
    | "failed"
    | "expired"
    | "unavailable"
    | "ignored"
    | "blocked";
  localDelivery: {
    attemptCount: number;
    lastAttemptAtMs: number | null;
    nextRetryAtMs: number | null;
    terminalAtMs: number | null;
    /** DM-7: a mailbox of the peer accepted a copy of the newest revision; no receipt yet. */
    mailboxStored: boolean;
    /** Authenticated mailbox progress; no device receipt is inferred from custody. */
    progress: "sending" | "sent" | "delivered" | "read" | null;
  } | null;
  /** Derived query facts. */
  issue: ActivityDeliveryIssue;
}

export interface RecentActivityResponse {
  revision: number;
  items: ActivityItemSnapshot[];
  providerItems: ContentProviderActivitySnapshot[];
}

export interface ContentProviderActivitySnapshot {
  sequence: number;
  occurredAtMs: number;
  direction: "inbound" | "outbound" | "internal";
  outcome:
    | "connected"
    | "accepted"
    | "rejected"
    | "malformed"
    | "invalid_signature"
    | "timed_out"
    | "rate_limited"
    | "retry_scheduled"
    | "transport_error";
  byteCount: number;
  contentIdPrefix: string | null;
  ciphertextHashPrefix: string;
  endpointIdPrefix: string | null;
  authorizedPeerAccountId: string | null;
}

export type ContentConditionPolicy = "require_allowed" | "allow_unknown" | "allow_constrained";

export interface ContentResourceSettings {
  binding: NativeSessionBinding;
  revision: number;
  policyRevision: number;
  enabled: boolean;
  paused: boolean;
  maxDiskBytes: number;
  maxContentCount: number;
  maxServeConcurrency: number;
  maxUploadBytesPerSecond: number;
  networkCondition: ContentConditionPolicy;
  batteryCondition: ContentConditionPolicy;
  networkSignal: "allowed" | "constrained" | "unknown";
  batterySignal: "allowed" | "constrained" | "unknown";
  /** Copies of other people's files this device keeps: what the limits govern. */
  ciphertextBytes: number;
  contentCount: number;
  /** The user's own uploads, always kept and served. */
  freeDiskBytes: number;
  ownCiphertextBytes: number;
  ownContentCount: number;
  receivedCiphertextBytes: number;
  receivedContentCount: number;
  /** Whether this device reshares copies right now. */
  decision:
    | "allowed"
    | "disabled"
    | "paused"
    | "bandwidth_limit"
    | "network_constrained"
    | "battery_constrained"
    | "serve_concurrency_limit";
}

export interface ContentResourcePolicyInput {
  binding: NativeSessionBinding;
  expectedRevision: number;
  enabled: boolean;
  paused: boolean;
  maxDiskBytes: number;
  maxContentCount: number;
  maxServeConcurrency: number;
  maxUploadBytesPerSecond: number;
  networkCondition: ContentConditionPolicy;
  batteryCondition: ContentConditionPolicy;
}

export interface ActivityCursorSnapshot {
  createdAtMs: number;
  deliveryId: string;
}

export interface ActivityPageResponse {
  revision: number;
  items: ActivityItemSnapshot[];
  nextCursor: ActivityCursorSnapshot | null;
}

export interface DeliveryActionResponse {
  /** Exact manual-call result. Cancel responses carry null. */
  retry: DeliveryRetryOutcome | null;
  revision: number;
  attempted: number;
  delivered: number;
  deferred: number;
  state: "cancelled" | null;
}

/**
 * `ConversationReplySnapshot` (test round 1, T20): the DM a reply answers,
 * resolved from this device's archive on every read. `deliveryId` is that
 * DM's own `deliveryId`, what `getConversationPageAround` jumps to. `missing`
 * is "Original message unavailable": never received here, or removed by
 * retention or clearing. `authorAccountId` (the local account for an outgoing
 * DM, the peer for an incoming one) and `excerpt` (the first line of its text,
 * at most 120 characters) are set only while it is `available`.
 * `mentionsReader`: the peer answered one of the local account's own DMs.
 */
export interface ConversationReplySnapshot {
  deliveryId: string;
  state: "available" | "missing";
  authorAccountId: string | null;
  excerpt: string | null;
  mentionsReader: boolean;
  /** The answered expression to localize, `null` for an ordinary reply. */
  expression?: "gif" | "sticker" | null;
}

/** One validated GIPHY reference a GIF DM carries. */
export interface ConversationGifSnapshot {
  id: string;
  title: string;
  animatedUrl: string;
  stillUrl: string;
  width: number;
  height: number;
}

/** A DM sticker (review M4): one still WebP whose bytes the host checks against `stickerId`. */
export interface ConversationStickerSnapshot {
  title: string;
  width: number;
  height: number;
  stickerId: string;
  /** The public pack the sender sent it from, when they attached one. */
  pack: StickerPackRef | null;
}

/** A sticker's public pack: who published it, which pack, which signed manifest. */
export interface StickerPackRef {
  author: string;
  packId: string;
  manifest: string;
}

export interface ConversationReactionSnapshot {
  emoji: string;
  count: number;
  reactedByMe: boolean;
}

export interface ConversationMessageSnapshot {
  direction: "incoming" | "outgoing";
  peerAccountId: string;
  deliveryId: string;
  packetId: string;
  createdAtMs: number;
  admittedAtMs: number;
  archiveSeq: string;
  /** The opaque page cursor that pages older messages from this one (creation time, then
   * arrival), as `nextBeforeSeq` does; absent on a message this device is still sending. */
  pageCursor?: string;
  /** As its author last edited it (P-MULTI-DEVICE-DM, D4); a DM with files: its caption. */
  text: string;
  /** #173: the host says this message mentions the local account; kept on a locked page. */
  mentionsMe?: boolean;
  /** When its author last edited it, `null` for a DM never edited; absent on one still sending. */
  editedAtMs?: number | null;
  /** This device cannot open the DM: `text` and `attachments` are empty. */
  unreadable?: boolean;
  /** The DM this one answers, `null` for one that answers nothing. */
  replyTo: ConversationReplySnapshot | null;
  /** The files the DM carries (test round 1, T29h), empty for one that carries none. */
  attachments: DmAttachmentSnapshot[];
  /** The GIPHY reference when this DM is a GIF, `null` otherwise. */
  gif?: ConversationGifSnapshot | null;
  /** A GIF reference that does not validate: show "GIF unavailable", never an image. */
  gifInvalid?: boolean;
  /** The sticker this DM's one file is, absent for every other DM. */
  sticker?: ConversationStickerSnapshot | null;
  /** Present participant winners; pending local rows omit these. */
  reactions?: readonly ConversationReactionSnapshot[];
  /** Polls: the card for a marked DM, `null` or absent for one that is not a poll. */
  poll?: import("./scopedMessageDto").ScopedPoll | null;
  /** #142: the shared pin register pins this DM (absent when false). */
  pinned?: boolean;
  /** #142: on a pinned-list row, when the newest pin action was stamped. */
  pinnedAtMs?: number;
  /** #142: on a pinned-list row, whether this account made that action. */
  pinnedByMe?: boolean;
  /** #182: a friend's shared copy, shown in the message info. */
  friendCopy?: boolean;
  /** The author forwarded this DM from another chat. */
  forwarded?: boolean;
  /** The author's AI agent wrote this DM through their bot `botName`; the author signed the mark. */
  aiSentBy?: { bot: string; botName: string };
  /** The preview the sender embedded for a link in the text; absent when none. */
  linkPreview?: import("./scopedMessageDto").LinkPreview;
  /** The sender-made posters of this DM's videos, as pairs of its attachment indexes. */
  videoPosters?: import("./scopedMessageDto").VideoPosterPair[];
  /** #220: stable references, spans in UTF-16 units of the shown text. */
  references?: readonly import("./scopedMessageDto").ScopedMessageReference[];
}

/** #142: one page of a DM conversation's shared pinned list. */
export interface DirectPinnedMessagesResponse {
  messages: ConversationMessageSnapshot[];
  nextCursor: string | null;
}

/**
 * How one DM file stands on this device (test round 1, T29h,
 * `src-tauri/src/state/dm_attachments.rs`): `available` once held here (the
 * sender's own copy, or a download), `downloading` while this session fetches
 * it, `waiting` while it waits for a device that has it and is fetched again
 * without anyone asking, `failed` when this session's last fetch failed for
 * good (`failure` then holds that fetch's error code), and `not_downloaded`
 * otherwise.
 */
export type DmAttachmentState = "available" | "downloading" | "waiting" | "not_downloaded" | "failed";

/** One file a DM carries; `dmAttachmentsBridge.ts` fetches, previews and saves it. */
export interface DmAttachmentSnapshot {
  contentId: string;
  fileName: string;
  mediaType: string;
  plaintextBytes: number;
  state: DmAttachmentState;
  failure: string | null;
  /**
   * While the backend runs a fetch of this file, the id `dm_cancel_attachment_fetch` takes to
   * stop it (the backend mints it per fetch); `null` otherwise.
   */
  fetchCancelId: string | null;
  /** While `state` is `waiting`: the ciphertext bytes here, and whether a retry runs now. */
  wait?: { receivedBytes: number; retrying: boolean } | null;
}

export interface ConversationPageResponse {
  revision: number;
  /** #173: the chat is locked and the Locked chats session is closed; rows carry no content. */
  locked?: boolean;
  messages: ConversationMessageSnapshot[];
  nextBeforeSeq: string | null;
  readThroughSeq: string | null;
  readThroughCreatedAtMs: number | null;
}

/**
 * The page of a conversation that holds one DM (test round 1, T20), newest
 * first: `nextBeforeSeq` pages older messages as a page's does, and
 * `hasNewer` says whether messages newer than the page remain.
 */
export interface ConversationAroundResponse extends ConversationPageResponse {
  hasNewer: boolean;
}

export interface MarkConversationReadResponse {
  revision: number;
  readThroughSeq: string;
}

export interface ClearConversationHistoryResponse {
  revision: number;
  removed: number;
}

// Every legacy room-protocol Space type and command (Space list/detail,
// channels, categories, invites, join requests/links, members/bans,
// messages, freshness diagnostics) was removed here in the S7b2e frontend
// cutover: the scoped protocol (ADR 0055, `src/bridge/scoped*Bridge.ts`)
// replaced the legacy Space UI, and the legacy backend commands those types
// described have no remaining frontend caller. `SpaceAttachmentSelection`
// and its two dependents below are the one exception -- they describe the
// protocol-agnostic attachment *selection* picker (`state/attachment_selections.rs`
// on the backend), which the scoped composer still reuses as-is (see
// `pickSpaceAttachments`/`discardSpaceAttachmentSelection`/
// `removeSpaceAttachmentSelectionFile` below, and
// `src/bridge/scopedAttachmentsBridge.ts`'s own doc, "reuses the desktop's
// existing, protocol-agnostic ... wrappers").

export interface SpaceAttachmentSelectionFile {
  fileName: string;
  sizeBytes: string;
}

export interface SpaceAttachmentSelection {
  selectionToken: string;
  files: SpaceAttachmentSelectionFile[];
  expiresAtMs: string;
  generation: number;
}

export interface RemoveSpaceAttachmentSelectionFileResponse {
  selection: SpaceAttachmentSelection | null;
}

export async function getAppSnapshot(): Promise<AppSnapshot> {
  await whenAccountsBound();
  return invoke<unknown>("get_app_snapshot").then(parseAppSnapshot);
}

/**
 * After a failed start, opens the local data again without restarting (`startup_recovery.rs`).
 * A refusal is `{ code }`, the startup failure `get_app_snapshot` reports from then on.
 */
export async function retryStartupOpen(): Promise<void> {
  await invoke<unknown>("retry_startup_open");
}

/**
 * Renames the data folder to a time-named sibling, deleting nothing, and restarts the app, which
 * then opens on onboarding; the promise settles only on a refusal. Only after `store_corrupt` or
 * `store_open_failed`; a refusal is `{ code }`: `startup_fresh_start_unavailable` or
 * `startup_fresh_start_failed`.
 */
export async function moveDataAsideAndRestart(): Promise<void> {
  await invoke<unknown>("move_data_aside_and_restart");
}

/**
 * The same move as Start fresh, but leaves a request naming the moved folder, so the next start
 * can offer to recover what is still readable. Deletes nothing; the promise settles only on a
 * refusal (`startup_fresh_start_unavailable` or `startup_fresh_start_failed`).
 */
export async function recoverDataAndRestart(): Promise<void> {
  await invoke<unknown>("recover_data_and_restart");
}

/** What "Export my data" copied: the new folder, the files copied and the files left out. */
export interface DataExportResult {
  destination: string;
  copied: number;
  failed: number;
}

/**
 * Copies the failed account's data folder into a new folder inside one the person picks, for a
 * disk that is full or failing. Nothing is moved or removed. `null`: the person cancelled the
 * picker. A refusal is `{ code }`: `data_export_unavailable`, `data_export_busy`,
 * `data_export_destination_inside` or `data_export_failed`.
 */
export async function exportDataFolder(): Promise<DataExportResult | null> {
  const value = await invoke<unknown>("export_data_folder");
  if (value === null) return null;
  const response = record(value, "Data export response");
  exactKeys(response, ["destination", "copied", "failed"], "Data export response");
  assertNonEmptyString(response.destination, "Data export destination");
  if (!Number.isSafeInteger(response.copied) || !Number.isSafeInteger(response.failed)) {
    throw new BridgeValidationError("Data export counts are invalid");
  }
  return {
    destination: response.destination,
    copied: response.copied as number,
    failed: response.failed as number,
  };
}

/** With `password`, the new device's keys are sealed with that app password (`appLockBridge.ts`). */
export function createAccount(password?: string): Promise<AccountBackupResponse> {
  return password === undefined
    ? invoke<unknown>("create_account").then(parseAccountBackupResponse)
    : invoke<unknown>("create_account", { password }).then(parseAccountBackupResponse);
}

export function resumeAccountBackup(): Promise<AccountBackupResponse> {
  return invoke<unknown>("resume_account_backup").then(parseAccountBackupResponse);
}

export function confirmAccountBackup(verificationWords: string[]): Promise<AppSnapshot> {
  return invoke<unknown>("confirm_account_backup", { verificationWords }).then(parseAppSnapshot);
}

/** With `password`, the new device's keys are sealed with that app password (`appLockBridge.ts`). */
export function importAccount(words: string, password?: string): Promise<AppSnapshot> {
  return invoke<unknown>(
    "import_account",
    password === undefined ? { words } : { words, password },
  ).then(parseAppSnapshot);
}

/**
 * #179 "Start empty": the restored account opens as soon as this device is authorized on the
 * account's verified history, with empty local data; another device's data or a trusted friend's
 * copy syncs in later. After the restore it stops the backup search holding the restore step (the
 * search keeps looking). Without any verified history yet the restore keeps waiting.
 */
export function startAccountRestoreEmpty(): Promise<AppSnapshot> {
  return invoke<unknown>("start_account_restore_empty").then(parseAppSnapshot);
}

/** Drops a staged restore that installed nothing; the device returns to onboarding. */
export function abandonAccountRestore(): Promise<AppSnapshot> {
  return invoke<unknown>("abandon_account_restore").then(parseAppSnapshot);
}

export function startDevicePairing(): Promise<AppSnapshot> {
  return invoke<unknown>("start_device_pairing").then(parseAppSnapshot);
}

export function startDevicePairingFromCode(pairingCode: string): Promise<AppSnapshot> {
  return invoke<unknown>("start_device_pairing_from_code", { pairingCode })
    .then(parseAppSnapshot);
}

/** The machine's default device name (its host name), prefilling "Name this device". */
export function localDeviceDefaultName(): Promise<string> {
  return invoke<string>("local_device_default_name");
}

/** Renames this device; the signed device declaration reaches the account's other devices. */
export function renameLocalDevice(name: string): Promise<AppSnapshot> {
  return invoke<unknown>("rename_local_device", { name }).then(parseAppSnapshot);
}

export function showPairingCode(rootPassword?: string): Promise<AppSnapshot> {
  return invoke<unknown>("show_pairing_code", { rootPassword }).then(parseAppSnapshot);
}

export function cancelPairingCode(sessionId: string): Promise<AppSnapshot> {
  return invoke<unknown>("cancel_pairing_code", { sessionId }).then(parseAppSnapshot);
}

export function resumeDevicePairing(sessionId: string): Promise<AppSnapshot> {
  return invoke<unknown>("resume_device_pairing", { sessionId }).then(parseAppSnapshot);
}

export function cancelDevicePairing(sessionId: string, confirmedInstalled = false): Promise<AppSnapshot> {
  const args = confirmedInstalled ? { sessionId, confirmedInstalled } : { sessionId };
  return invoke<unknown>("cancel_device_pairing", args).then(parseAppSnapshot);
}

/** Answers the words; a picker sends the four words it picked for the host to compare. */
export function answerPairingWords(
  sessionId: string,
  matches: boolean,
  pickedWords?: readonly string[],
): Promise<AppSnapshot> {
  return invoke<unknown>("answer_pairing_words", {
    sessionId, matches, pickedWords: pickedWords === undefined ? null : [...pickedWords],
  }).then(parseAppSnapshot);
}

/** UX-4: cancels this device's running approval (while connecting, or at the words). */
export function cancelPairingApproval(): Promise<AppSnapshot> {
  return invoke<unknown>("cancel_pairing_approval").then(parseAppSnapshot);
}

export function enableDeviceAdmin(words: string, rootPassword?: string): Promise<AppSnapshot> {
  return invoke<unknown>("enable_device_admin", { words, rootPassword }).then(parseAppSnapshot);
}

export function approvePairing(
  pairingCode: string,
  rootPassword?: string,
): Promise<ApprovedPairingResponse> {
  return invoke<unknown>("approve_pairing", { pairingCode, rootPassword })
    .then(parseApprovedPairing)
    .then((result) => {
      suppressInboxChange(`deviceAdded:${result.pairedDeviceId}:${result.pairedDeviceGeneration}`);
      return result;
    });
}

export function revokeDevice(
  deviceId: string,
  deviceGeneration: number,
  rootPassword?: string,
): Promise<DeviceRevokeResponse> {
  suppressInboxChange(`deviceRemoved:${deviceId}:${deviceGeneration}`);
  return invoke<unknown>("revoke_device", {
    deviceId,
    deviceGeneration,
    rootPassword,
  }).then(parseDeviceRevoke);
}

/** The windows the device-message cleanup offers, in ms: 1 hour, 24 hours, 7 days. */
export type DeviceCleanupWindowMs = 3_600_000 | 86_400_000 | 604_800_000;

function parseMessageCount(value: unknown): number {
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 0) {
    throw new BridgeValidationError("Device message count is invalid");
  }
  return value;
}

/** How many messages the device sent inside the window (they are deleted by the call below). */
export function countDeviceMessages(
  deviceId: string,
  deviceGeneration: number,
  windowMs: DeviceCleanupWindowMs,
): Promise<number> {
  return invoke<unknown>("count_device_messages", { deviceId, deviceGeneration, windowMs }).then(
    parseMessageCount,
  );
}

/** Deletes what the device sent inside the window, everywhere; answers how many were deleted. */
export function deleteDeviceMessages(
  deviceId: string,
  deviceGeneration: number,
  windowMs: DeviceCleanupWindowMs,
): Promise<number> {
  return invoke<unknown>("delete_device_messages", { deviceId, deviceGeneration, windowMs }).then(
    parseMessageCount,
  );
}

/** #34: one of the account's other devices in the restore step. */
export interface OwnDeviceReview {
  deviceId: string;
  deviceGeneration: number;
  name: string | null;
  platform: string | null;
  lastSeenMs: number | null;
  /** Pre-selected for removal: not seen for 14 days. */
  unused: boolean;
  /** On a restored device, not seen since this restore: the restore step pre-selects it too. */
  unseenSinceRestore: boolean;
  inactive: boolean;
}

export interface DevicesRemoveResponse {
  revision: number;
  snapshot: AppSnapshot | null;
  /** Removals signed and durable when the call returned. */
  removed: number;
  /** #180: removals still running in the background; each device's `removal` says how far. */
  pending: number;
  incomplete: boolean;
}

/** #59: where a direct ask of a friend for the backup stands. */
export type RestoreAskPhase = "connecting" | "found" | "restoring";

/** #59: how a direct ask of a friend for the backup ended. */
export type RestoreAskOutcome =
  | "installed"
  | "incomplete"
  | "needs_confirm"
  | "review"
  | "no_copy"
  | "unreachable"
  | "needs_unlock"
  | "invalid_code";

/**
 * Asking a friend outside a restore: what their copy would add to this device, by name, before
 * anything merges. `documents` are the copy's webview settings; the webview fills only the ones it
 * has not set.
 */
export interface BackupMergeReview {
  offerId: string;
  holderName: string | null;
  createdAtMs: number | null;
  /** One entry per friend it brings back; null where no name is known. */
  friends: (string | null)[];
  /** One entry per Space it brings back; null where the copy names none. */
  spaces: (string | null)[];
  /** The native settings it fills: set in the copy, never set here. */
  settings: number;
  documents: { key: string; value: string }[];
}

/** What merging a reviewed copy added. */
export interface BackupMergeResult {
  contacts: number;
  contactsWaiting: number;
  contactsFailed: number;
  spaces: number;
  /** The native settings it filled; the webview fills its own documents. */
  settings: number;
  preferences: { language: string; theme: string; documents: { key: string; value: string }[] };
  settingsSkipped: string[];
}

/** #32: the trusted-friend backup search after a restore from the recovery words. */
/** #65: the source chosen with the recovery words (`features/recovery/recoverySource.ts`). */
export type RestoreSource = "device" | "friend" | "file" | "empty";

/** Full native identity. Version counters alone can tie across devices. */
export interface RestoreCopyKey {
  owner: string;
  version: string;
  authorDeviceId: string;
  authorGeneration: number | null;
  ciphertextHash: string;
}

type InstallAction = { kind: "install"; key: RestoreCopyKey; token: string };
type UnlockAction = InstallAction | { kind: "fetch"; target: string };
export type RestoreBackupAction = UnlockAction | { kind: "defer"; key: RestoreCopyKey; token: string }
  | { kind: "apply"; key: RestoreCopyKey } | { kind: "retry" };

export type RestoreBackupSearch =
  | { kind: "none" }
  | { kind: "changed" }
  | { kind: "failed" }
  | {
      kind: "searching"; untilMs: number; foreground: boolean; deviceName?: string | null; deviceSynced?: boolean;
      /** #65: the source noted with this device's restore. */
      source?: RestoreSource | null;
    }
  | { kind: "found"; version: string }
  | { kind: "needs_unlock"; action: UnlockAction }
  | {
      kind: "confirm_install";
      action: InstallAction;
      holderAccount: string | null;
      holderName: string | null;
      version: string;
      foundAtMs: number;
      /** #64: when the copy was made and what it holds; null when this device cannot read it. */
      preview: { createdAtMs: number | null; contacts: number; spaces: number } | null;
      /** RT-12: the version of a newer backup the restore learned of; this copy is older. */
      newerKnown: string | null;
    }
  /** #59: a direct ask of one friend runs (`askFriendForRestoreBackup`). */
  | { kind: "asking"; holderName: string | null; phase: RestoreAskPhase }
  | {
      kind: "installed";
      /** Null when the installed summary has no outstanding delivery. */
      key: RestoreCopyKey | null;
      version: string;
      contacts: number;
      contactsWaiting: number;
      contactsFailed: number;
      spaces: number;
      recordsLeft: number;
      /** Only a completed explicit apply carries a finish hash, even without preferences. */
      ciphertextHash: string | null;
      preferences: BackupMergeResult["preferences"] | null;
      settingsSkipped: string[];
      history: { parts: number; entries: number; imported: number; refused: number; incomplete: boolean } | null;
    }
  | { kind: "ended"; installed: boolean };

export function restoreDeviceReview(): Promise<OwnDeviceReview[]> {
  return invoke<OwnDeviceReview[]>("restore_device_review");
}

export function removeDevices(
  devices: { deviceId: string; deviceGeneration: number }[],
  rootPassword?: string,
): Promise<DevicesRemoveResponse> {
  for (const device of devices)
    suppressInboxChange(`deviceRemoved:${device.deviceId}:${device.deviceGeneration}`);
  return invoke<unknown>("remove_devices", { devices, rootPassword }).then(parseDevicesRemove);
}

export function keepUnusedDevice(deviceId: string, deviceGeneration: number): Promise<void> {
  return invoke<void>("keep_unused_device", { deviceId, deviceGeneration });
}

function restoreKey(value: unknown): RestoreCopyKey {
  const key = record(value, "Restore copy");
  exactKeys(key, ["owner", "version", "authorDeviceId", "authorGeneration", "ciphertextHash"], "Restore copy");
  assertScopedId(key.owner, "Restore owner");
  assertNativeCounter(key.version, "Restore version");
  assertScopedId(key.authorDeviceId, "Backup author");
  if (key.authorGeneration !== null) assertGeneration(key.authorGeneration, "Backup generation");
  assertScopedId(key.ciphertextHash, "Backup hash");
  return { owner: key.owner, version: key.version, authorDeviceId: key.authorDeviceId,
    authorGeneration: key.authorGeneration, ciphertextHash: key.ciphertextHash };
}

function sameRestoreKey(a: RestoreCopyKey, b: RestoreCopyKey): boolean {
  return a.owner === b.owner && a.version === b.version && a.authorDeviceId === b.authorDeviceId &&
    a.authorGeneration === b.authorGeneration && a.ciphertextHash === b.ciphertextHash;
}

function restoreAction(value: unknown): RestoreBackupAction {
  const action = record(value, "Restore action");
  switch (action.kind) {
    case "defer":
    case "install":
      exactKeys(action, ["kind", "key", "token"], "Restore review");
      assertScopedId(action.token, "Restore review token");
      return { kind: action.kind, key: restoreKey(action.key), token: action.token };
    case "fetch":
      exactKeys(action, ["kind", "target"], "Restore fetch");
      assertScopedId(action.target, "Restore fetch target");
      return { kind: "fetch", target: action.target };
    case "apply":
      exactKeys(action, ["kind", "key"], "Restore apply");
      return { kind: "apply", key: restoreKey(action.key) };
    case "retry":
      exactKeys(action, ["kind"], "Restore retry");
      return { kind: "retry" };
    default:
      throw new BridgeValidationError("Invalid restore action");
  }
}

function checkDocuments(value: unknown): void {
  for (const item of array(value, "Backup documents")) {
    const document = record(item, "Backup document");
    exactKeys(document, ["key", "value"], "Backup document");
    assertNonEmptyString(document.key, "Backup document key");
    if (typeof document.value !== "string") throw new BridgeValidationError("Invalid backup document");
  }
}

function checkRestoreDelivery(status: Record<string, unknown>, apply?: RestoreCopyKey): void {
  const key = status.key === null ? null : restoreKey(status.key);
  if ((key && key.version !== status.version) || (apply && (!key || !sameRestoreKey(apply, key)))) {
    throw new BridgeValidationError("Restore delivery changed");
  }
  const skipped = array(status.settingsSkipped, "Skipped settings");
  let incomplete = false;
  if (status.history !== null) {
    if (!apply) throw new BridgeValidationError("Unexpected history on status read");
    const history = record(status.history, "Restore history");
    exactKeys(history, ["parts", "entries", "imported", "refused", "incomplete"], "Restore history");
    assertSafeCount(history.parts, "History parts");
    assertSafeCount(history.entries, "History entries");
    assertSafeCount(history.imported, "Imported entries");
    assertSafeCount(history.refused, "Refused entries");
    assertBoolean(history.incomplete, "History incomplete");
    if (history.imported + history.refused > history.entries || (history.refused > 0 && !history.incomplete)) {
      throw new BridgeValidationError("Inconsistent history result");
    }
    incomplete = history.incomplete;
  }
  if (!apply || incomplete) {
    if (status.ciphertextHash !== null || status.preferences !== null || skipped.length !== 0) {
      throw new BridgeValidationError("Unexpected restore completion");
    }
    return;
  }
  if (status.ciphertextHash !== apply.ciphertextHash) throw new BridgeValidationError("Invalid restore acknowledgement");
  for (const name of skipped) assertNonEmptyString(name, "Skipped setting");
  if (status.preferences !== null) {
    const prefs = record(status.preferences, "Restore preferences");
    exactKeys(prefs, ["language", "theme", "documents"], "Restore preferences");
    if (typeof prefs.language !== "string" || typeof prefs.theme !== "string") {
      throw new BridgeValidationError("Invalid restore preferences");
    }
    checkDocuments(prefs.documents);
  }
}

function parseRestoreStatus(value: unknown, action?: RestoreBackupAction): RestoreBackupSearch {
  const status = record(value, "Restore status");
  const shape = (...fields: string[]) => exactKeys(status, ["kind", ...fields], "Restore status");
  if (action?.kind === "apply" && status.kind !== "installed" && status.kind !== "changed" && status.kind !== "failed") {
    throw new BridgeValidationError("Missing restore delivery");
  }
  switch (status.kind) {
    case "none":
    case "changed":
    case "failed":
      shape();
      break;
    case "ended":
      shape("installed");
      assertBoolean(status.installed, "Restore ended");
      break;
    case "found":
      shape("version");
      assertNativeCounter(status.version, "Found version");
      break;
    case "asking":
      shape("holderName", "phase");
      assertOptionalString(status.holderName, "Holder name");
      assertClosedValue(status.phase, ["connecting", "found", "restoring"], "Ask phase");
      break;
    case "searching":
      shape("deviceName", "deviceSynced", "untilMs", "foreground", "source");
      assertOptionalString(status.deviceName, "Device name");
      assertBoolean(status.deviceSynced, "Device synced");
      assertSafeCount(status.untilMs, "Search deadline");
      assertBoolean(status.foreground, "Foreground search");
      if (status.source !== null) assertClosedValue(status.source, ["device", "friend", "file", "empty"], "Restore source");
      break;
    case "needs_unlock": {
      shape("action");
      const next = restoreAction(status.action);
      if (next.kind !== "fetch" && next.kind !== "install") throw new BridgeValidationError("Invalid unlock action");
      break;
    }
    case "confirm_install": {
      shape("action", "holderAccount", "holderName", "version", "foundAtMs", "preview", "newerKnown");
      const next = restoreAction(status.action);
      if (next.kind !== "install" || next.key.version !== status.version) throw new BridgeValidationError("Invalid review");
      assertOptionalScopedId(status.holderAccount, "Backup holder");
      assertOptionalString(status.holderName, "Holder name");
      assertSafeCount(status.foundAtMs, "Backup discovery time");
      if (status.newerKnown !== null) assertNativeCounter(status.newerKnown, "Newer version");
      if (status.preview !== null) {
        const preview = record(status.preview, "Backup preview");
        exactKeys(preview, ["createdAtMs", "contacts", "spaces"], "Backup preview");
        if (preview.createdAtMs !== null) assertSafeCount(preview.createdAtMs, "Backup time");
        assertSafeCount(preview.contacts, "Backup contacts");
        assertSafeCount(preview.spaces, "Backup Spaces");
      }
      break;
    }
    case "installed":
      shape("key", "version", "contacts", "contactsWaiting", "contactsFailed", "spaces",
        "recordsLeft", "ciphertextHash", "preferences", "settingsSkipped", "history");
      assertNativeCounter(status.version, "Installed version");
      for (const field of ["contacts", "contactsWaiting", "contactsFailed", "spaces", "recordsLeft"]) {
        assertSafeCount(status[field], field);
      }
      checkRestoreDelivery(status, action?.kind === "apply" ? action.key : undefined);
      if (action?.kind === "install" && (!status.key || !sameRestoreKey(action.key, restoreKey(status.key)))) {
        throw new BridgeValidationError("Installed copy changed");
      }
      break;
    default:
      throw new BridgeValidationError("Invalid restore status");
  }
  return value as RestoreBackupSearch;
}

export async function restoreBackupSearch(): Promise<RestoreBackupSearch> {
  return parseRestoreStatus(await invoke<unknown>("restore_backup_search"));
}

/** Submit exactly the action shown before the unlock prompt. Only apply delivers settings. */
export async function confirmRestoreBackup(
  input: RestoreBackupAction,
  rootPassword?: string,
): Promise<RestoreBackupSearch> {
  const action = restoreAction(input);
  return parseRestoreStatus(await invoke<unknown>("confirm_restore_backup", { action, rootPassword }), action);
}

/**
 * #59: asks one trusted friend directly for the backup, by friend code (short or permanent) or by
 * a known friend's account. Runs up to about a minute; meanwhile the search reads `asking`. Outside
 * a restore it installs nothing: `review` says what the copy would add.
 */
export async function askFriendForRestoreBackup(
  target: { code: string } | { accountId: string },
  rootPassword?: string,
): Promise<{ outcome: RestoreAskOutcome; status: RestoreBackupSearch; review: BackupMergeReview | null }> {
  const result = record(await invoke<unknown>("ask_friend_for_restore_backup", { ...target, rootPassword }), "Restore ask");
  exactKeys(result, ["outcome", "status", "review", "offerId"], "Restore ask");
  assertClosedValue(result.outcome, ["installed", "incomplete", "needs_confirm", "review", "no_copy", "unreachable",
    "needs_unlock", "invalid_code"] as const, "Restore outcome");
  const status = parseRestoreStatus(result.status);
  let mergeReview: BackupMergeReview | null = null;
  if (result.review !== null) {
    if (result.outcome !== "review") throw new BridgeValidationError("Unexpected merge review");
    assertScopedId(result.offerId, "Backup offer");
    const review = record(result.review, "Merge review");
    exactKeys(review, ["holderName", "createdAtMs", "friends", "spaces", "settings", "documents"], "Merge review");
    assertOptionalString(review.holderName, "Holder name");
    if (review.createdAtMs !== null) assertSafeCount(review.createdAtMs, "Backup time");
    for (const field of ["friends", "spaces"]) {
      for (const name of array(review[field], field)) assertOptionalString(name, field);
    }
    assertSafeCount(review.settings, "Merge settings");
    checkDocuments(review.documents);
    mergeReview = { ...(result.review as Omit<BackupMergeReview, "offerId">), offerId: result.offerId };
  } else if (result.outcome === "review" || result.offerId !== null) {
    throw new BridgeValidationError("Invalid merge offer");
  }
  return { outcome: result.outcome, status, review: mergeReview };
}

/** Merges the copy the person reviewed: only what this device lacks joins. */
export function mergeFriendBackup(offerId: string): Promise<BackupMergeResult> {
  assertScopedId(offerId, "Backup offer");
  return invoke<BackupMergeResult>("merge_friend_backup", { offerId });
}

/** Drops the copy the person reviewed. */
export function declineFriendBackup(offerId: string): Promise<void> {
  assertScopedId(offerId, "Backup offer");
  return invoke<void>("decline_friend_backup", { offerId });
}

/** #59: whether this account was restored from its recovery words on this device. */
export function restoreBackupAvailable(): Promise<boolean> {
  return invoke<boolean>("restore_backup_available");
}

/**
 * #65: keeps the source chosen with the recovery words with this device's restore, and with `settle`
 * that the person went on from the restore step, so its prompts never offer themselves again. Never
 * a fresh start. Whether it was saved (false before the restore's search opened).
 */
export function noteRestoreAttempt(source: RestoreSource | null, settle: boolean): Promise<boolean> {
  return invoke<boolean>("note_restore_attempt", { source, settle });
}

export function skipRestoreBackupSearch(): Promise<void> {
  return invoke<void>("skip_restore_backup_search");
}

/** RT-2: one holder that answered the restore as a friend; `name` when it is a contact here. */
export interface RestoreAnsweredFriend {
  accountId: string;
  name: string | null;
}

/** RT-2: the holders that answered the restore as friends and wait for the person's choice. */
export function restoreAnsweredFriends(): Promise<RestoreAnsweredFriend[]> {
  return invoke<RestoreAnsweredFriend[]>("restore_answered_friends");
}

/** RT-2: sends friend requests to the kept holders; the skipped ones are never asked. */
export function decideRestoreAnsweredFriends(keep: string[], skip: string[]): Promise<void> {
  return invoke<void>("decide_restore_answered_friends", { keep, skip });
}

/** Test round 1, T9: the most bytes a profile photo may have (`PROFILE_SMALL_AVATAR_BYTES`). */
export const PROFILE_AVATAR_MAX_BYTES = 55_138;
/** Test round 1, T9: the most pixels a profile photo may have a side. */
export const PROFILE_AVATAR_MAX_DIMENSION = 512;

export type ProfileAvatarMediaType = "image/png" | "image/webp" | "image/jpeg";

/**
 * What `updateProfile` does with the profile photo (test round 1, T9): `keep` it, `remove` it, or
 * `set` a still PNG, WebP or JPEG the caller already cropped and compressed to at most
 * `PROFILE_AVATAR_MAX_BYTES` bytes and `PROFILE_AVATAR_MAX_DIMENSION` pixels a side. The backend
 * checks the photo again and refuses one that is no small avatar with `profile_avatar_empty`,
 * `profile_avatar_too_large`, `profile_avatar_unsupported_type`, `profile_avatar_animated`,
 * `profile_avatar_dimensions` or `profile_avatar_malformed`.
 */
export type ProfileAvatarChange =
  { kind: "keep" } | { kind: "remove" } | { kind: "set"; bytes: Uint8Array };

/**
 * C25: what `updateProfile` does with the profile banner: `keep` it, `remove` it (the default
 * banner shows), or `set` a built-in backdrop key of 1 to 40 `[a-z0-9-]`.
 */
export type ProfileBannerChange =
  { kind: "keep" } | { kind: "remove" } | { kind: "set"; key: string };

/** A profile photo as `readProfileAvatar` returns it: its bytes, ready for a `Blob`, and its type. */
export interface ProfileAvatarImage {
  bytes: ArrayBuffer;
  mediaType: ProfileAvatarMediaType;
}

/**
 * Sets the local account's profile. Friends receive the new profile card and, test round 1, T9,
 * Space members the new member card, the photo in both; the snapshot's `profile.hasAvatar` and
 * `profile.revision` show the result. C25: `banner` keeps, removes or sets the banner's backdrop
 * key, which friends' cards carry; a key of the wrong shape is refused with
 * `profile_banner_invalid`.
 */
export function updateProfile(
  displayName: string,
  about: string,
  status: string,
  avatar: ProfileAvatarChange = { kind: "keep" },
  banner: ProfileBannerChange = { kind: "keep" },
): Promise<AppSnapshot> {
  return invoke<unknown>("update_profile", {
    displayName,
    about,
    status,
    avatar: profileAvatarInput(avatar),
    banner: banner.kind === "keep" ? null : banner,
  }).then(parseAppSnapshot);
}

/** The `update_profile` command's `avatar` argument: `null` keeps the photo. */
function profileAvatarInput(
  avatar: ProfileAvatarChange,
): null | { kind: "remove" } | { kind: "set"; avatarBase64: string } {
  switch (avatar.kind) {
    case "keep":
      return null;
    case "remove":
      return { kind: "remove" };
    case "set":
      return { kind: "set", avatarBase64: encodeBase64(avatar.bytes) };
  }
}

const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a] as const;
const RIFF = [0x52, 0x49, 0x46, 0x46] as const;
const WEBP = [0x57, 0x45, 0x42, 0x50] as const;
const JPEG_START = [0xff, 0xd8, 0xff] as const;

function startsWith(bytes: Uint8Array, prefix: readonly number[]): boolean {
  return prefix.every((byte, index) => bytes[index] === byte);
}

/** A profile photo's type from its signature; `null` when it is none of the three. */
export function profileAvatarMediaType(bytes: Uint8Array): ProfileAvatarMediaType | null {
  if (startsWith(bytes, PNG_SIGNATURE)) return "image/png";
  if (bytes.length >= 12 && startsWith(bytes, RIFF) && startsWith(bytes.subarray(8), WEBP)) {
    return "image/webp";
  }
  if (startsWith(bytes, JPEG_START)) return "image/jpeg";
  return null;
}

/**
 * Test round 1, T9: the profile photo this device holds of `accountId` -- the local account's, an
 * accepted friend's or a fellow Space member's -- or `null` when it holds none. Nothing is fetched:
 * a photo arrives with the friend's profile card or the member's card. The bytes come raw
 * (`profile_avatar` answers with a `tauri::ipc::Response`); make a `blob:` URL of them, as the CSP
 * allows no `data:`, and read again when the account's profile revision changes (the snapshot's
 * `profile.revision`, a contact's `profile.revision`) or a Space's state invalidates. Rejects with
 * the backend's `{ code }`: `invalid_account_id` or `profile_avatar_unavailable`.
 */
export async function readProfileAvatar(accountId: string): Promise<ProfileAvatarImage | null> {
  if (!/^[0-9a-f]{64}$/u.test(accountId)) {
    throw new BridgeValidationError("accountId is invalid");
  }
  const value = await invoke<unknown>("profile_avatar", { accountId });
  if (!(value instanceof ArrayBuffer)) {
    throw new BridgeValidationError("Profile avatar response is invalid");
  }
  if (value.byteLength === 0) return null;
  const mediaType = profileAvatarMediaType(new Uint8Array(value));
  if (mediaType === null) {
    throw new BridgeValidationError("Profile avatar response is invalid");
  }
  return { bytes: value, mediaType };
}

/** Delivery evidence for the loaded outgoing messages, independent of the Activity page. */
export type MessageDeliverySnapshot = Pick<ActivityItemSnapshot,
  "deliveryId" | "packetId" | "peerAccountId" | "direction" | "packetKind" | "state" | "localDelivery">;

export function getMessageDeliveries(peerAccountId: string, deliveryIds: string[]): Promise<MessageDeliverySnapshot[]> {
  return invoke<MessageDeliverySnapshot[]>("get_message_deliveries", { peerAccountId, deliveryIds });
}

export function getRecentActivity(): Promise<RecentActivityResponse> {
  return invoke<RecentActivityResponse>("get_recent_activity");
}

export function getContentResourceSettings(): Promise<ContentResourceSettings> {
  return invoke<unknown>("get_content_resource_settings").then(parseContentResourceSettings);
}

export function updateContentResourceSettings(
  settings: ContentResourcePolicyInput,
): Promise<ContentResourceSettings> {
  validateContentResourceInput(settings);
  return invoke<unknown>("update_content_resource_settings", {
    settings,
  }).then(parseContentResourceSettings);
}

export function getActivityPage(
  after: ActivityCursorSnapshot | null,
): Promise<ActivityPageResponse> {
  return invoke<ActivityPageResponse>("get_activity_page", { after });
}

export function retryDelivery(
  peerAccountId: string,
  deliveryId: string,
): Promise<DeliveryActionResponse> {
  return invoke<DeliveryActionResponse>("retry_delivery", {
    peerAccountId,
    deliveryId,
  });
}

export function cancelDelivery(
  peerAccountId: string,
  deliveryId: string,
): Promise<DeliveryActionResponse> {
  return invoke<DeliveryActionResponse>("cancel_delivery", {
    peerAccountId,
    deliveryId,
  });
}

export function getConversationPage(
  peerAccountId: string,
  beforeSeq: string | null,
): Promise<ConversationPageResponse> {
  return invoke<unknown>("get_conversation_page", { peerAccountId, beforeSeq })
    .then(parseConversationPage);
}

/**
 * The page of the conversation with `peerAccountId` that holds the DM
 * `deliveryId` (test round 1, T20), for jumping to a replied-to DM that is
 * not loaded yet. `message_history_failed` when this device archives no DM
 * of the conversation under it.
 */
export function getConversationPageAround(
  peerAccountId: string,
  deliveryId: string,
): Promise<ConversationAroundResponse> {
  return invoke<unknown>("get_conversation_page_around", { peerAccountId, deliveryId })
    .then(parseConversationAround);
}

/**
 * Edits one of the local account's own DMs, `deliveryId` in the conversation
 * with `peerAccountId`, to say `text` (P-MULTI-DEVICE-DM, D4): for a DM with
 * files, its caption. `direct_message_change_unavailable` for a DM that is not
 * the account's own or not held here, `direct_message_edit_empty` for blank text.
 */
export function editDirectMessage(
  peerAccountId: string,
  deliveryId: string,
  text: string,
): Promise<PacketDeliveryResponse> {
  return invoke<unknown>("edit_direct_message", {
    peerAccountId,
    deliveryId,
    text,
  }).then(parsePacketDelivery);
}

/** #142: pins or unpins one DM; `dm_pin_target_missing` when it is gone. */
export function pinDirectMessage(
  peerAccountId: string,
  deliveryId: string,
  pinned: boolean,
): Promise<void> {
  return invoke<void>("pin_direct_message", { peerAccountId, deliveryId, pinned });
}

/** #142: one page of the conversation's shared pinned list. */
export function pinnedDirectMessages(
  peerAccountId: string,
  before: string | null = null,
): Promise<DirectPinnedMessagesResponse> {
  return invoke<unknown>("pinned_direct_messages", { peerAccountId, before })
    .then(parsePinnedConversationPage);
}

/** Adds or removes the local account's reaction using the normal encrypted send path. */
export function setDirectMessageReaction(
  peerAccountId: string,
  deliveryId: string,
  emoji: string,
  present: boolean,
): Promise<PacketDeliveryResponse> {
  return invoke<unknown>("react_to_direct_message", {
    peerAccountId,
    deliveryId,
    emoji,
    present,
  }).then(parsePacketDelivery);
}

/**
 * Deletes one of the local account's own DMs for everyone (P-MULTI-DEVICE-DM,
 * D4); `direct_message_change_unavailable` as for an edit.
 */
export function deleteDirectMessage(
  peerAccountId: string,
  deliveryId: string,
): Promise<PacketDeliveryResponse> {
  return invoke<unknown>("delete_direct_message", {
    peerAccountId,
    deliveryId,
  }).then(parsePacketDelivery);
}

/**
 * A DM from the friend that this build parked because a newer Yappers wrote it
 * (P-FORWARD-COMPAT): shown as a placeholder where it was written, and as the
 * message itself once an update knows its content type.
 */
export interface ConversationPlaceholderSnapshot {
  deliveryId: string;
  packetId: string;
  contentType: string;
  createdAtMs: number;
}

/** The parked DMs of the conversation with `peerAccountId`, oldest parked first. */
export async function getConversationPlaceholders(
  peerAccountId: string,
): Promise<ConversationPlaceholderSnapshot[]> {
  const value = await invoke<unknown>("get_conversation_placeholders", { peerAccountId });
  if (!Array.isArray(value))
    throw new BridgeValidationError("Conversation placeholders are invalid");
  return value.map((item) => {
    const entry = record(item, "Conversation placeholder");
    const { deliveryId, packetId, contentType, createdAtMs } = entry;
    if (
      typeof deliveryId !== "string" ||
      !/^[0-9a-f]{32}$/u.test(deliveryId) ||
      typeof packetId !== "string" ||
      !/^[0-9a-f]{64}$/u.test(packetId) ||
      typeof contentType !== "string" ||
      contentType.length === 0 ||
      typeof createdAtMs !== "number" ||
      !Number.isSafeInteger(createdAtMs) ||
      createdAtMs < 0
    ) {
      throw new BridgeValidationError("Conversation placeholder is invalid");
    }
    return { deliveryId, packetId, contentType, createdAtMs };
  });
}

/**
 * Sends a DM saying `text`; `replyTo`, a DM's `deliveryId` in this
 * conversation, makes it a reply (test round 1, T20). Every text DM goes out
 * this way, as one structured direct message. A reply to a DM of another
 * conversation is `direct_message_reply_outside_conversation`.
 */
export function sendDirectMessage(
  peerAccountId: string,
  text: string,
  replyTo: string | null = null,
  requestId: string | null = null,
  forwarded = false,
): Promise<PacketDeliveryResponse> {
  return invoke<unknown>("send_direct_message", {
    peerAccountId,
    text,
    replyTo,
    // FE-02: the kept send request this DM commits; a request sent already answers with it.
    ...(requestId === null ? {} : { requestId }),
    // Forwarding: the DM goes labelled forwarded from another chat.
    ...(forwarded ? { forwarded: true } : {}),
  }).then(parsePacketDelivery);
}

/**
 * Polls: what sending one DM poll did. `setupFailed` means the fallback
 * message went out but its definition did not; the caller may retry with
 * `targetDeliveryId` set to `message.deliveryId`.
 */
export interface DirectPollResponse {
  message: PacketDeliveryResponse;
  definitionDeliveryId: string | null;
  setupFailed: boolean;
}

/** Polls: sends a DM poll, or only its definition when `targetDeliveryId` names a sent fallback. */
export function sendDirectPoll(
  peerAccountId: string,
  question: string,
  options: string[],
  multiple: boolean,
  showVoters: boolean,
  endsAtMs: number | null,
  targetDeliveryId: string | null = null,
): Promise<DirectPollResponse> {
  return invoke<unknown>("send_direct_poll", {
    peerAccountId,
    question,
    options,
    multiple,
    showVoters,
    endsAtMs,
    targetDeliveryId,
  }).then((value) => {
    const response = record(value, "Direct poll response");
    const definition = response.definitionDeliveryId;
    if (definition !== null && (typeof definition !== "string" || !/^[0-9a-f]{32}$/u.test(definition))) {
      throw new BridgeValidationError("Direct poll definition delivery is invalid");
    }
    if (typeof response.setupFailed !== "boolean") {
      throw new BridgeValidationError("Direct poll setup flag is invalid");
    }
    return {
      message: parsePacketDelivery(response.message),
      definitionDeliveryId: definition,
      setupFailed: response.setupFailed,
    };
  });
}

/** Polls: one page of a DM poll option's voters. */
export function directPollVoters(
  peerAccountId: string,
  deliveryId: string,
  option: number,
  limit: number,
): Promise<{ accountIds: string[]; next: string | null }> {
  return invoke<unknown>("direct_poll_voters", {
    peerAccountId,
    deliveryId,
    option,
    limit,
  }).then((value) => {
    const response = record(value, "Direct poll voters response");
    if (!Array.isArray(response.accountIds) || response.next !== null) {
      throw new BridgeValidationError("Direct poll voters response is invalid");
    }
    return {
      accountIds: response.accountIds.map((accountId) => {
        if (typeof accountId !== "string" || !/^[0-9a-f]{64}$/u.test(accountId)) {
          throw new BridgeValidationError("Direct poll voter is invalid");
        }
        return accountId;
      }),
      next: null,
    };
  });
}

/** Polls: sets this account's whole current choice set on a DM poll, or withdraws it with zero. */
export function setDirectPollVote(
  peerAccountId: string,
  deliveryId: string,
  choices: number,
): Promise<PacketDeliveryResponse> {
  return invoke<unknown>("set_direct_poll_vote", {
    peerAccountId,
    deliveryId,
    choices,
  }).then(parsePacketDelivery);
}

/** Polls: ends the author's DM poll early. */
export function endDirectPoll(
  peerAccountId: string,
  deliveryId: string,
): Promise<PacketDeliveryResponse> {
  return invoke<unknown>("end_direct_poll", {
    peerAccountId,
    deliveryId,
  }).then(parsePacketDelivery);
}

/** One GIF the picker picked, as GIPHY's response named it. */
export interface GifInput {
  id: string;
  title: string;
  animatedUrl: string;
  stillUrl: string;
  width: number;
  height: number;
}

/** Sends one GIPHY GIF reference as a DM; the host validates it (`gif_invalid`). */
export function sendDirectGif(
  peerAccountId: string,
  gif: GifInput,
  replyTo: string | null = null,
): Promise<PacketDeliveryResponse> {
  return invoke<unknown>("dm_send_gif", { peerAccountId, gif, replyTo })
    .then(parsePacketDelivery);
}

/**
 * Sends one personal sticker as a DM (review M4); the host reads and checks
 * its bytes. `packId` names the public pack it was picked from: the host
 * attaches that pack's reference only while the pack is published.
 */
export function sendDirectSticker(
  peerAccountId: string,
  stickerId: string,
  title: string,
  replyTo: string | null = null,
  packId: string | null = null,
  forwarded = false,
): Promise<PacketDeliveryResponse> {
  return invoke<unknown>("dm_send_sticker", { peerAccountId, stickerId, title, replyTo, packId,
    ...(forwarded ? { forwarded: true } : {}) })
    .then(parsePacketDelivery);
}

/** One DM sticker's WebP, refused by the host unless it hashes to the sticker's id. */
export function directStickerBytes(peerAccountId: string, deliveryId: string): Promise<Uint8Array> {
  return invoke<number[]>("dm_sticker_bytes", { peerAccountId, deliveryId }).then((value) => {
    if (!Array.isArray(value)) throw new BridgeValidationError("dm_sticker_bytes");
    return Uint8Array.from(value);
  });
}

export function markConversationRead(
  peerAccountId: string,
  archiveSeq: string,
): Promise<MarkConversationReadResponse> {
  return invoke<MarkConversationReadResponse>("mark_conversation_read", {
    peerAccountId,
    archiveSeq,
  });
}

export function clearConversationHistory(
  peerAccountId: string,
): Promise<ClearConversationHistoryResponse> {
  return invoke<ClearConversationHistoryResponse>("clear_conversation_history", {
    peerAccountId,
  });
}

const U64_MAX = 18_446_744_073_709_551_615n;
const U32_MAX = 4_294_967_295;
const SPACE_ATTACHMENT_FILE_LIMIT = 8;
const SPACE_ATTACHMENT_FILE_NAME_BYTES = 255;

function parseCanonicalBase64UrlBytes(
  value: unknown,
  expectedByteLength: number,
  field: string,
): Uint8Array {
  const expectedEncodedLength = Math.ceil((expectedByteLength * 8) / 6);
  if (
    typeof value !== "string" ||
    value.length !== expectedEncodedLength ||
    !/^[A-Za-z0-9_-]+$/u.test(value)
  ) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  const padding = "=".repeat((4 - (value.length % 4)) % 4);
  let binary: string;
  try {
    binary = atob(value.replace(/-/gu, "+").replace(/_/gu, "/") + padding);
  } catch {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  const bytes = Uint8Array.from(binary, (character) => character.charCodeAt(0));
  if (bytes.length !== expectedByteLength || bytes.every((byte) => byte === 0)) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  const canonical = btoa(String.fromCharCode(...bytes))
    .replace(/\+/gu, "-")
    .replace(/\//gu, "_")
    .replace(/=+$/u, "");
  if (canonical !== value) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  return bytes;
}

export function assertSpaceAttachmentSelectionToken(value: unknown): asserts value is string {
  parseCanonicalBase64UrlBytes(value, 32, "Space attachment selection token");
}

function parseSpaceAttachmentSelectionFile(value: unknown): SpaceAttachmentSelectionFile {
  const file = record(value, "Space attachment selection file");
  exactKeys(file, ["fileName", "sizeBytes"], "Space attachment selection file");
  if (
    typeof file.fileName !== "string" ||
    file.fileName.length === 0 ||
    new TextEncoder().encode(file.fileName).length > SPACE_ATTACHMENT_FILE_NAME_BYTES
  ) {
    throw new BridgeValidationError("Space attachment selection fileName is invalid");
  }
  assertCanonicalU64(file.sizeBytes, "Space attachment selection sizeBytes");
  return { fileName: file.fileName, sizeBytes: file.sizeBytes };
}

export function parseSpaceAttachmentSelection(value: unknown): SpaceAttachmentSelection {
  const selection = record(value, "Space attachment selection");
  exactKeys(
    selection,
    ["selectionToken", "files", "expiresAtMs", "generation"],
    "Space attachment selection",
  );
  assertSpaceAttachmentSelectionToken(selection.selectionToken);
  const files = array(selection.files, "Space attachment selection files");
  if (files.length === 0 || files.length > SPACE_ATTACHMENT_FILE_LIMIT) {
    throw new BridgeValidationError("Space attachment selection files are invalid");
  }
  const parsedFiles = files.map(parseSpaceAttachmentSelectionFile);
  assertCanonicalU64(selection.expiresAtMs, "Space attachment selection expiresAtMs");
  assertU32(selection.generation, "Space attachment selection generation");
  return {
    selectionToken: selection.selectionToken,
    files: parsedFiles,
    expiresAtMs: selection.expiresAtMs,
    generation: selection.generation,
  };
}

export function parseNullableSpaceAttachmentSelection(
  value: unknown,
): SpaceAttachmentSelection | null {
  return value === null ? null : parseSpaceAttachmentSelection(value);
}

export function parseRemoveSpaceAttachmentSelectionFileResponse(
  value: unknown,
  requestSelection: SpaceAttachmentSelection,
  attachmentIndex: number,
): RemoveSpaceAttachmentSelectionFileResponse {
  const response = record(value, "Remove Space attachment selection file response");
  exactKeys(response, ["selection"], "Remove Space attachment selection file response");
  const selection = parseNullableSpaceAttachmentSelection(response.selection);
  if (requestSelection.files.length === 1) {
    if (selection !== null) {
      throw new BridgeValidationError(
        "Remove Space attachment selection final response is invalid",
      );
    }
    return { selection: null };
  }
  if (selection === null) {
    throw new BridgeValidationError("Remove Space attachment selection response is invalid");
  }
  const expectedFiles = requestSelection.files.filter((_file, index) => index !== attachmentIndex);
  if (
    selection.selectionToken !== requestSelection.selectionToken ||
    selection.generation !== requestSelection.generation + 1 ||
    selection.expiresAtMs !== requestSelection.expiresAtMs ||
    selection.files.length !== expectedFiles.length ||
    selection.files.some(
      (file, index) =>
        file.fileName !== expectedFiles[index]?.fileName ||
        file.sizeBytes !== expectedFiles[index]?.sizeBytes,
    )
  ) {
    throw new BridgeValidationError("Remove Space attachment selection response is invalid");
  }
  return { selection };
}

function assertCanonicalU64(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || !/^(0|[1-9][0-9]*)$/u.test(value) || BigInt(value) > U64_MAX) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function assertU32(value: unknown, field: string, positive = false): asserts value is number {
  if (
    typeof value !== "number" ||
    !Number.isInteger(value) ||
    value < (positive ? 1 : 0) ||
    value > U32_MAX
  ) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function record(value: unknown, context: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new BridgeValidationError(`${context} is invalid`);
  }
  return value as Record<string, unknown>;
}

function array(value: unknown, context: string): unknown[] {
  if (!Array.isArray(value)) {
    throw new BridgeValidationError(`${context} is invalid`);
  }
  return value;
}

function exactKeys(value: Record<string, unknown>, keys: readonly string[], context: string): void {
  if (
    Object.keys(value).length !== keys.length ||
    keys.some((key) => !Object.prototype.hasOwnProperty.call(value, key))
  ) {
    throw new BridgeValidationError(`${context} shape is invalid`);
  }
}

export function pickSpaceAttachments(
  spaceId: string,
  channelId: string,
): Promise<SpaceAttachmentSelection | null> {
  return invoke<unknown>("pick_space_attachments", {
    spaceId,
    channelId,
  }).then(parseNullableSpaceAttachmentSelection);
}

export function discardSpaceAttachmentSelection(
  spaceId: string,
  channelId: string,
  selectionToken: string,
): Promise<{ discarded: boolean }> {
  assertSpaceAttachmentSelectionToken(selectionToken);
  return invoke<{ discarded: boolean }>("discard_space_attachment_selection", {
    spaceId,
    channelId,
    selectionToken,
  });
}

export function removeSpaceAttachmentSelectionFile(
  spaceId: string,
  channelId: string,
  selectionSnapshot: SpaceAttachmentSelection,
  attachmentIndex: number,
): Promise<RemoveSpaceAttachmentSelectionFileResponse> {
  const requestSelection = parseSpaceAttachmentSelection(selectionSnapshot);
  assertU32(attachmentIndex, "Space attachment selection attachmentIndex");
  if (attachmentIndex >= requestSelection.files.length) {
    throw new BridgeValidationError("Space attachment selection attachmentIndex is invalid");
  }
  if (requestSelection.files.length > 1 && requestSelection.generation === U32_MAX) {
    throw new BridgeValidationError("Space attachment selection generation is invalid");
  }
  return invoke<unknown>("remove_space_attachment_selection_file", {
    spaceId,
    channelId,
    selectionToken: requestSelection.selectionToken,
    attachmentIndex,
    expectedSelectionGeneration: requestSelection.generation,
  }).then((response) =>
    parseRemoveSpaceAttachmentSelectionFileResponse(response, requestSelection, attachmentIndex),
  );
}

export { commandErrorCode } from "./commandErrors";

/** #37: the device clock warning (`getMessageClockNotice`). */
export interface MessageClockNotice {
  /** How far off this device's clock is, in ms (positive: behind). */
  offsetMs: number;
  /** Whether message stamps use our servers' time meanwhile. */
  corrected: boolean;
}

/**
 * #37: how far off this device's clock is against our servers or, without them, signed peer
 * times, when that is worth telling the user, else null. A `messageClock` invalidation says
 * when it changed.
 */
export async function getMessageClockNotice(): Promise<MessageClockNotice | null> {
  const value = await invoke<unknown>("message_clock_notice");
  if (value === null) return null;
  if (typeof value !== "object") throw new BridgeValidationError("Message clock notice is invalid");
  const { offsetMs, corrected } = value as Record<string, unknown>;
  if (typeof offsetMs !== "number" || !Number.isSafeInteger(offsetMs) || typeof corrected !== "boolean") {
    throw new BridgeValidationError("Message clock notice is invalid");
  }
  return { offsetMs, corrected };
}
