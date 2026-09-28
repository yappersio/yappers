import { invoke } from "@tauri-apps/api/core";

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
    }
  | {
      state: "recovery_required";
      accountId: string | null;
      deviceId: string | null;
      deviceGeneration: number | null;
      backupPending: boolean;
    };

export type JoinerPairingSnapshot = { session_id: string } & (
  | {
      state: "waiting";
      pairing_code: string;
      expires_at_ms: number;
    }
  | { state: "catching_up" }
  | { state: "installing" }
  | { state: "cancelling" }
  | {
      state: "recovery";
      history_unavailable: boolean;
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
  "timed_out" | "source_unavailable" | "interrupted" | "failed";

export interface ProfileSnapshot {
  displayName: string;
  about: string | null;
  status: string | null;
  hasAvatar: boolean;
  revision: number;
}

export interface ContactSnapshot {
  accountId: string;
  state: "pending" | "ignored" | "accepted" | "blocked";
  requestId: string | null;
  profile: ContactProfileSnapshot | null;
  canAccept: boolean;
  canIgnore: boolean;
  canBlock: boolean;
}

export interface ContactProfileSnapshot {
  displayName: string;
  about: string | null;
  status: string | null;
  hasAvatar: boolean;
  revision: number | null;
}

export interface DeviceListSnapshot {
  manifestId: string;
  items: DeviceSnapshot[];
}

export interface DeviceSnapshot {
  deviceId: string;
  deviceGeneration: number;
  status: "active" | "revoked" | "conflict" | "inactive";
  isLocal: boolean;
  irohEndpointId: string | null;
}

export interface AppSnapshot {
  revision: number;
  backend: {
    storeOpen: boolean;
    schemaVersion: number;
    supportedSchemaVersion: number;
    contentStorageDegraded: boolean;
    network: {
      state:
        | "unconfigured"
        | "waiting_for_account"
        | "starting"
        | "ready"
        | "error"
        | "stopped";
    };
    mailbox: {
      state: "disabled" | "starting" | "ready" | "degraded" | "stopped";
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

export interface FriendControlResponse {
  snapshot: AppSnapshot;
  requestId: string;
  deliveryId: string;
  packetId: string;
  deliveryPath: "direct_receipt" | "mailbox_submitted" | "deferred";
  receiptVerified: boolean;
  outboxPending: boolean;
  localFriendInvitePrepared: boolean;
  deliveryStateDegraded: boolean;
  networkRefreshFailed: boolean;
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

export interface ActivityItemSnapshot {
  deliveryId: string;
  packetId: string;
  localDeviceId: string;
  localDeviceGeneration: number;
  direction: "incoming" | "outgoing";
  peerAccountId: string;
  deliveryRevision: number;
  packetKind: "generic" | "friend_request" | "friend_decision";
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
  } | null;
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

export type ContentConditionPolicy =
  "require_allowed" | "allow_unknown" | "allow_constrained";

export interface ContentResourceSettings {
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
  retentionMs: number;
  networkSignal: "allowed" | "constrained" | "unknown";
  batterySignal: "allowed" | "constrained" | "unknown";
  ciphertextBytes: number;
  contentCount: number;
  decision:
    | "allowed"
    | "disabled"
    | "paused"
    | "bandwidth_limit"
    | "network_constrained"
    | "battery_constrained"
    | "disk_limit"
    | "content_count_limit"
    | "serve_concurrency_limit";
}

export interface ContentResourcePolicyInput {
  expectedRevision: number;
  enabled: boolean;
  paused: boolean;
  maxDiskBytes: number;
  maxContentCount: number;
  maxServeConcurrency: number;
  maxUploadBytesPerSecond: number;
  networkCondition: ContentConditionPolicy;
  batteryCondition: ContentConditionPolicy;
  retentionMs: number;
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
  revision: number;
  attempted: number;
  delivered: number;
  deferred: number;
  state: "cancelled" | null;
  mailboxDelete: "not_queued" | "deleted" | "failed" | null;
}

export interface ConversationMessageSnapshot {
  direction: "incoming" | "outgoing";
  peerAccountId: string;
  deliveryId: string;
  packetId: string;
  createdAtMs: number;
  admittedAtMs: number;
  archiveSeq: string;
  text: string;
}

export interface ConversationPageResponse {
  revision: number;
  messages: ConversationMessageSnapshot[];
  nextBeforeSeq: string | null;
  readThroughSeq: string | null;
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

export function getAppSnapshot(): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("get_app_snapshot");
}

export function createAccount(): Promise<AccountBackupResponse> {
  return invoke<AccountBackupResponse>("create_account");
}

export function resumeAccountBackup(): Promise<AccountBackupResponse> {
  return invoke<AccountBackupResponse>("resume_account_backup");
}

export function confirmAccountBackup(
  verificationWords: string[],
): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("confirm_account_backup", { verificationWords });
}

export function importAccount(words: string): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("import_account", { words });
}

export function startDevicePairing(): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("start_device_pairing");
}

export function resumeDevicePairing(sessionId: string): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("resume_device_pairing", { sessionId });
}

export function cancelDevicePairing(sessionId: string): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("cancel_device_pairing", { sessionId });
}

export function enableDeviceAdmin(words: string): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("enable_device_admin", { words });
}

export function approvePairing(
  pairingCode: string,
): Promise<ApprovedPairingResponse> {
  return invoke<ApprovedPairingResponse>("approve_pairing", { pairingCode });
}

export function revokeDevice(
  deviceId: string,
  deviceGeneration: number,
): Promise<DeviceRevokeResponse> {
  return invoke<DeviceRevokeResponse>("revoke_device", {
    deviceId,
    deviceGeneration,
  });
}

export function prepareFriendInvite(): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("prepare_friend_invite");
}

export function updateProfile(
  displayName: string,
  about: string,
  status: string,
): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("update_profile", { displayName, about, status });
}

export function requestFriend(
  friendInvite: string,
  displayName: string,
): Promise<FriendControlResponse> {
  return invoke<FriendControlResponse>("request_friend", {
    friendInvite,
    displayName,
  });
}

export function acceptContact(
  requestId: string,
): Promise<FriendControlResponse> {
  return invoke<FriendControlResponse>("accept_contact", { requestId });
}

export function sendPacket(
  peerAccountId: string,
  contentType: string,
  payload: Uint8Array,
): Promise<PacketDeliveryResponse> {
  return invoke<PacketDeliveryResponse>("send_packet", {
    peerAccountId,
    contentType,
    payload: Array.from(payload),
  });
}

export function getRecentActivity(): Promise<RecentActivityResponse> {
  return invoke<RecentActivityResponse>("get_recent_activity");
}

export function getContentResourceSettings(): Promise<ContentResourceSettings> {
  return invoke<ContentResourceSettings>("get_content_resource_settings");
}

export function updateContentResourceSettings(
  settings: ContentResourcePolicyInput,
): Promise<ContentResourceSettings> {
  return invoke<ContentResourceSettings>("update_content_resource_settings", {
    settings,
  });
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
  return invoke<ConversationPageResponse>("get_conversation_page", {
    peerAccountId,
    beforeSeq,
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
  return invoke<ClearConversationHistoryResponse>(
    "clear_conversation_history",
    {
      peerAccountId,
    },
  );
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
    throw new Error(`${field} is invalid`);
  }
  const padding = "=".repeat((4 - (value.length % 4)) % 4);
  let binary: string;
  try {
    binary = atob(value.replace(/-/gu, "+").replace(/_/gu, "/") + padding);
  } catch {
    throw new Error(`${field} is invalid`);
  }
  const bytes = Uint8Array.from(binary, (character) => character.charCodeAt(0));
  if (
    bytes.length !== expectedByteLength ||
    bytes.every((byte) => byte === 0)
  ) {
    throw new Error(`${field} is invalid`);
  }
  const canonical = btoa(String.fromCharCode(...bytes))
    .replace(/\+/gu, "-")
    .replace(/\//gu, "_")
    .replace(/=+$/u, "");
  if (canonical !== value) {
    throw new Error(`${field} is invalid`);
  }
  return bytes;
}

function assertSpaceAttachmentSelectionToken(
  value: unknown,
): asserts value is string {
  parseCanonicalBase64UrlBytes(
    value,
    32,
    "Space attachment selection token",
  );
}

function parseSpaceAttachmentSelectionFile(
  value: unknown,
): SpaceAttachmentSelectionFile {
  const file = record(value, "Space attachment selection file");
  exactKeys(file, ["fileName", "sizeBytes"], "Space attachment selection file");
  if (
    typeof file.fileName !== "string" ||
    file.fileName.length === 0 ||
    new TextEncoder().encode(file.fileName).length >
      SPACE_ATTACHMENT_FILE_NAME_BYTES
  ) {
    throw new Error("Space attachment selection fileName is invalid");
  }
  assertCanonicalU64(file.sizeBytes, "Space attachment selection sizeBytes");
  return { fileName: file.fileName, sizeBytes: file.sizeBytes };
}

function parseSpaceAttachmentSelection(
  value: unknown,
): SpaceAttachmentSelection {
  const selection = record(value, "Space attachment selection");
  exactKeys(
    selection,
    ["selectionToken", "files", "expiresAtMs", "generation"],
    "Space attachment selection",
  );
  assertSpaceAttachmentSelectionToken(selection.selectionToken);
  const files = array(selection.files, "Space attachment selection files");
  if (files.length === 0 || files.length > SPACE_ATTACHMENT_FILE_LIMIT) {
    throw new Error("Space attachment selection files are invalid");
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

function parseNullableSpaceAttachmentSelection(
  value: unknown,
): SpaceAttachmentSelection | null {
  return value === null ? null : parseSpaceAttachmentSelection(value);
}

function parseRemoveSpaceAttachmentSelectionFileResponse(
  value: unknown,
  requestSelection: SpaceAttachmentSelection,
  attachmentIndex: number,
): RemoveSpaceAttachmentSelectionFileResponse {
  const response = record(value, "Remove Space attachment selection file response");
  exactKeys(
    response,
    ["selection"],
    "Remove Space attachment selection file response",
  );
  const selection = parseNullableSpaceAttachmentSelection(response.selection);
  if (requestSelection.files.length === 1) {
    if (selection !== null) {
      throw new Error("Remove Space attachment selection final response is invalid");
    }
    return { selection: null };
  }
  if (selection === null) {
    throw new Error("Remove Space attachment selection response is invalid");
  }
  const expectedFiles = requestSelection.files.filter(
    (_file, index) => index !== attachmentIndex,
  );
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
    throw new Error("Remove Space attachment selection response is invalid");
  }
  return { selection };
}

function assertCanonicalU64(
  value: unknown,
  field: string,
): asserts value is string {
  if (
    typeof value !== "string" ||
    !/^(0|[1-9][0-9]*)$/u.test(value) ||
    BigInt(value) > U64_MAX
  ) {
    throw new Error(`${field} is invalid`);
  }
}

function assertU32(
  value: unknown,
  field: string,
  positive = false,
): asserts value is number {
  if (
    typeof value !== "number" ||
    !Number.isInteger(value) ||
    value < (positive ? 1 : 0) ||
    value > U32_MAX
  ) {
    throw new Error(`${field} is invalid`);
  }
}

function record(value: unknown, context: string): Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new Error(`${context} is invalid`);
  }
  return value as Record<string, unknown>;
}

function array(value: unknown, context: string): unknown[] {
  if (!Array.isArray(value)) {
    throw new Error(`${context} is invalid`);
  }
  return value;
}

function exactKeys(
  value: Record<string, unknown>,
  keys: readonly string[],
  context: string,
): void {
  if (
    Object.keys(value).length !== keys.length ||
    keys.some((key) => !Object.prototype.hasOwnProperty.call(value, key))
  ) {
    throw new Error(`${context} shape is invalid`);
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
    throw new Error("Space attachment selection attachmentIndex is invalid");
  }
  if (
    requestSelection.files.length > 1 &&
    requestSelection.generation === U32_MAX
  ) {
    throw new Error("Space attachment selection generation is invalid");
  }
  return invoke<unknown>("remove_space_attachment_selection_file", {
    spaceId,
    channelId,
    selectionToken: requestSelection.selectionToken,
    attachmentIndex,
    expectedSelectionGeneration: requestSelection.generation,
  }).then((response) =>
    parseRemoveSpaceAttachmentSelectionFileResponse(
      response,
      requestSelection,
      attachmentIndex,
    ),
  );
}

export function ignoreContact(
  peerAccountId: string,
  requestId: string,
): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("ignore_contact", { peerAccountId, requestId });
}

export function blockContact(peerAccountId: string): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("block_contact", { peerAccountId });
}

/**
 * Lifts the local account's block of a contact (plan slice S40b). No friendship comes back: the
 * contact is gone, and either side may send a new request. Refused with `contact_not_blocked` when
 * the contact is not blocked.
 */
export function unblockContact(peerAccountId: string): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("unblock_contact", { peerAccountId });
}

/**
 * Ends the friendship with an accepted contact on both sides (THEME2, owner 2026-09-28). Nothing
 * is blocked: either side may send a new request later. Refused with `contact_not_friend` when the
 * contact is not an accepted friend; otherwise with block's error codes.
 */
export function removeFriend(peerAccountId: string): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("remove_friend", { peerAccountId });
}

export function commandErrorCode(error: unknown): string {
  if (typeof error === "object" && error !== null && "code" in error) {
    return String((error as BackendCommandError).code);
  }
  return "backend_unavailable";
}
