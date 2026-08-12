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

export type JoinerPairingSnapshot =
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
  | { state: "failed"; reason: PairingFailure };

export type PairingFailure =
  | "timed_out"
  | "source_unavailable"
  | "interrupted"
  | "failed";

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
    prereleaseDataArchived: boolean;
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

export type ContentConditionPolicy = "require_allowed" | "allow_unknown" | "allow_constrained";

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

export type SpaceVisibility = "public" | "unlisted";
export type SpaceJoinPolicy = "open" | "approval_required";
export type SpaceRole = "owner" | "admin" | "member";
export type SpaceSyncState =
  | "bootstrap_pending"
  | "catching_up"
  | "retrying"
  | "ready"
  | "denied"
  | "degraded";
export type SpaceCapability =
  | "send_messages"
  | "manage_metadata"
  | "manage_channels"
  | "invite_members"
  | "review_join_requests"
  | "manage_members"
  | "manage_admins"
  | "transfer_ownership"
  | "ban_members";
export type SpaceControlDeliveryState =
  | "not_started"
  | "pending"
  | "received"
  | "retired";
export type SpaceMembershipState =
  | "unavailable"
  | "not_member"
  | "grant_pending"
  | "bootstrap_pending"
  | "catching_up"
  | "ready"
  | "degraded";
export type SpaceUnreadReason =
  | "incomplete_history"
  | "retention_boundary"
  | "cursor_unavailable"
  | "incomplete_aggregate"
  | "local_unavailable";
export type SpaceUnreadState =
  | { kind: "none" }
  | { kind: "exact"; count: number }
  | { kind: "marker_only"; reason: SpaceUnreadReason }
  | { kind: "unknown"; reason: SpaceUnreadReason };

export interface SpaceSummary {
  spaceId: string;
  revision: string;
  name: string;
  avatarAsset: string | null;
  visibility: SpaceVisibility;
  joinPolicy: SpaceJoinPolicy;
  role: SpaceRole;
  syncState: SpaceSyncState | null;
  unread: SpaceUnreadState;
  mentionUnread: SpaceUnreadState;
}

export interface SpacesPageResponse {
  revision: string;
  accountId: string;
  spaces: SpaceSummary[];
  nextCursor: string | null;
}

export interface SpaceChannelSummary {
  channelId: string;
  kind: "text";
  name: string;
  topic: string | null;
  position: number;
  categoryId: string | null;
  archived: boolean;
  allowedActions: Array<"update" | "archive">;
  unread: SpaceUnreadState;
  mentionUnread: SpaceUnreadState;
}

export interface SpaceCategorySummary {
  categoryId: string;
  name: string;
  position: number;
  allowedActions: Array<"update" | "archive">;
}

export interface CreateSpaceResponse {
  spaceId: string;
  roomRevision: string;
  write: "inserted" | "already_applied";
}

export type SpaceChannelTopicChange =
  | { kind: "unchanged" }
  | { kind: "set"; value: string }
  | { kind: "clear" };

export interface AuthoredSpaceChannel {
  channelId: string;
  kind: "text";
  name: string;
  topic: string | null;
  position: number;
  archived: boolean;
}

export interface SpaceChannelMutationResponse {
  spaceId: string;
  operationId: string;
  roomRevision: string;
  write: "inserted" | "already_applied";
  archived: boolean;
  channel: AuthoredSpaceChannel;
}

export interface AuthoredSpaceCategory {
  categoryId: string;
  name: string;
  position: number;
  archived: boolean;
}

export interface SpaceCategoryMutationResponse {
  spaceId: string;
  operationId: string;
  roomRevision: string;
  write: "inserted" | "already_applied";
  archived: boolean;
  category: AuthoredSpaceCategory;
}

export type SpaceChannelCategoryAssignment =
  | { kind: "clear" }
  | { kind: "set"; categoryId: string };

export interface SpaceAvatarMutationResponse {
  spaceId: string;
  operationId: string | null;
  roomRevision: string;
  write: "inserted" | "already_applied";
  name: string;
  hasAvatar: boolean;
}

export interface SpaceDetail {
  spaceId: string;
  revision: string;
  name: string;
  avatarAsset: string | null;
  visibility: SpaceVisibility;
  joinPolicy: SpaceJoinPolicy;
  role: SpaceRole;
  isMember: boolean;
  isBanned: boolean;
  categories: SpaceCategorySummary[];
  channels: SpaceChannelSummary[];
  capabilities: SpaceCapability[];
  runtimeRevision: string;
  syncState: SpaceSyncState | null;
  unread: SpaceUnreadState;
  mentionUnread: SpaceUnreadState;
}

export interface SpaceDetailResponse {
  revision: string;
  space: SpaceDetail;
}

export interface SpaceMessageReaction {
  accountId: string;
  reaction: string;
}

export type SpaceMessageAllowedAction =
  | "edit"
  | "delete"
  | "add_reaction"
  | "remove_reaction"
  | "pin"
  | "unpin";

export interface SpaceMessageAttachment {
  attachmentId: string;
  ciphertextBytes: string;
}

export interface SpaceMessage {
  messageId: string;
  authorAccountId: string;
  createdAtMs: string;
  logicalOrder: string;
  text: string | null;
  mentionedAccountIds: string[];
  attentionMentionedAccountIds: string[];
  attachments: SpaceMessageAttachment[];
  edited: boolean;
  deleted: boolean;
  pinned: boolean;
  reactions: SpaceMessageReaction[];
  threadParentMessageId: string | null;
  allowedActions: SpaceMessageAllowedAction[];
}

export interface SpaceMessagesPageResponse {
  revision: string;
  spaceId: string;
  channelId: string;
  spaceRevision: string;
  messages: SpaceMessage[];
  nextCursor: string | null;
}

export interface SpaceMessageSearchPageResponse {
  revision: string;
  spaceId: string;
  channelId: string;
  spaceRevision: string;
  results: SpaceMessage[];
  nextCursor: string | null;
}

export interface SendSpaceMessageResponse {
  spaceId: string;
  channelId: string;
  messageId: string;
  operationId: string;
  roomRevision: string;
  write: "inserted" | "already_applied";
  outboxWrite: "enqueued" | "duplicate" | null;
  durabilityState: "pending" | "replicated" | "expired" | "dead_letter" | null;
}

export interface SpaceMessageCreatePayload {
  text: string | null;
  mentionedAccountIds: string[];
  attachmentSelectionToken: string | null;
}

export interface SpaceAttachmentSelectionFile {
  fileName: string;
  sizeBytes: string;
}

export interface SpaceAttachmentSelection {
  selectionToken: string;
  files: SpaceAttachmentSelectionFile[];
  expiresAtMs: string;
}

export type SpaceAttachmentStatus =
  | "denied"
  | "unavailable"
  | "downloading"
  | "verified"
  | "available"
  | "degraded"
  | "queued"
  | "remote";

export interface SpaceAttachmentProviderClaim {
  providerAccountId: string;
  available: boolean;
  generation: number;
}

export interface SpaceAttachmentStateResponse {
  roomId: string;
  attachmentId: string;
  status: SpaceAttachmentStatus;
  descriptorCommitment: string | null;
  contentId: string | null;
  ciphertextBlobHash: string | null;
  ciphertextBytes: string | null;
  providerClaims: SpaceAttachmentProviderClaim[];
  servingEligible: boolean;
  candidateGrants: number;
}

export interface FetchSpaceAttachmentResponse {
  roomId: string;
  attachmentId: string;
  completedLocally: boolean;
  ciphertextBytes: string;
  providerAttempts: number;
  getRequests: number;
}

export interface ExportSpaceAttachmentResponse {
  cancelled: boolean;
  fileName: string | null;
  mediaType: string | null;
  plaintextBytes: string | null;
}

export type SpaceMessageEditPayload =
  | { text: string; mentionedAccountIds: string[] }
  | { text: null; mentionedAccountIds: [] };

export interface MarkSpaceChannelReadResponse {
  spaceId: string;
  channelId: string;
  messageId: string;
  roomRevision: string;
  write: "inserted" | "updated" | "unchanged";
}

export type SpaceMessageAction =
  | ({ kind: "edit" } & SpaceMessageEditPayload)
  | { kind: "delete" }
  | { kind: "add_reaction"; reaction: string }
  | { kind: "remove_reaction"; reaction: string }
  | { kind: "pin" }
  | { kind: "unpin" };

export interface SpaceMessageActionResponse {
  spaceId: string;
  channelId: string;
  messageId: string;
  operationId: string | null;
  roomRevision: string;
  write: "inserted" | "no_change";
  outboxWrite: "enqueued" | "duplicate" | null;
  durabilityState:
    | "pending"
    | "replicated"
    | "expired"
    | "dead_letter"
    | null;
}

export interface IncomingSpaceInvite {
  direction: "incoming";
  spaceId: string;
  inviteOperationId: string;
  inviterAccountId: string;
  targetAccountId: string;
  name: string;
  visibility: SpaceVisibility;
  receivedAtMs: string;
  inviteState: "active" | "revoked" | "consumed" | "invalid" | "unavailable";
  joinDeliveryState: SpaceControlDeliveryState;
  membershipState: SpaceMembershipState;
  allowedActions: Array<"accept">;
}

export interface IncomingSpaceInvitesPageResponse {
  revision: string;
  accountId: string;
  direction: "incoming";
  records: IncomingSpaceInvite[];
  nextCursor: string | null;
}

export interface OutgoingSpaceInvite {
  direction: "outgoing";
  spaceId: string;
  inviteOperationId: string;
  inviterAccountId: string;
  targetAccountId: string;
  name: string;
  visibility: SpaceVisibility;
  authoredAtMs: string;
  dispatchedAtMs: string | null;
  inviteState: "active" | "revoked" | "consumed" | "invalid" | "unavailable";
  inviteDeliveryState: SpaceControlDeliveryState;
  allowedActions: Array<"revoke">;
}

export interface OutgoingSpaceInvitesPageResponse {
  revision: string;
  accountId: string;
  direction: "outgoing";
  records: OutgoingSpaceInvite[];
  nextCursor: string | null;
}

export interface SpaceJoinRequest {
  spaceId: string;
  requesterAccountId: string;
  inviteOperationId: string;
  requestNonce: string;
  requestedAtMs: string;
  state: "pending" | "approved";
  allowedActions: Array<"approve">;
}

export interface SpaceJoinRequestsPageResponse {
  revision: string;
  accountId: string;
  spaceId: string;
  spaceRevision: string;
  records: SpaceJoinRequest[];
  nextCursor: string | null;
}

export type SpaceMemberRole = "owner" | "admin" | "member";
export type SpaceMemberAllowedAction =
  | "grant_admin"
  | "revoke_admin"
  | "transfer_ownership"
  | "remove"
  | "ban";

export interface SpaceMemberProfile {
  displayName: string;
  status: null;
  avatarAsset: string | null;
}

export interface SpaceMember {
  accountId: string;
  role: SpaceMemberRole;
  profile: SpaceMemberProfile | null;
  allowedActions: SpaceMemberAllowedAction[];
}

export interface SpaceBan {
  accountId: string;
  bannedAtOperationId: string;
}

export interface SpaceMembersPageResponse {
  revision: string;
  accountId: string;
  spaceId: string;
  spaceRevision: string;
  members: SpaceMember[];
  bans: SpaceBan[];
  nextCursor: string | null;
}

export type SpaceGovernanceChange =
  | { kind: "grant_admin"; targetAccountId: string }
  | { kind: "revoke_admin"; targetAccountId: string }
  | { kind: "transfer_ownership"; targetAccountId: string }
  | { kind: "remove"; targetAccountId: string }
  | { kind: "ban"; targetAccountId: string };

export interface SpaceGovernanceMutationResponse {
  spaceId: string;
  targetAccountId: string;
  operationId: string | null;
  roomRevision: string;
  write: "inserted" | "no_change";
}

export interface AcceptSpaceInviteResponse {
  spaceId: string;
  inviteOperationId: string;
  requestNonce: string;
  deliveryId: string;
  deliveryRevision: number;
  packetId: string;
  state: "pending" | "received" | "retired";
  write: "inserted" | "already_accepted";
}

export interface ApproveSpaceJoinRequestResponse {
  spaceId: string;
  requesterAccountId: string;
  grantOperationId: string;
  roomRevision: string;
  write: "inserted" | "already_approved";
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

export function confirmAccountBackup(verificationWords: string[]): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("confirm_account_backup", { verificationWords });
}

export function importAccount(words: string): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("import_account", { words });
}

export function startDevicePairing(): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("start_device_pairing");
}

export function resumeDevicePairing(): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("resume_device_pairing");
}

export function cancelDevicePairing(): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("cancel_device_pairing");
}

export function enableDeviceAdmin(words: string): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("enable_device_admin", { words });
}

export function approvePairing(pairingCode: string): Promise<ApprovedPairingResponse> {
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
  return invoke<FriendControlResponse>("request_friend", { friendInvite, displayName });
}

export function acceptContact(requestId: string): Promise<FriendControlResponse> {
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
  return invoke<ContentResourceSettings>("update_content_resource_settings", { settings });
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
  return invoke<ClearConversationHistoryResponse>("clear_conversation_history", {
    peerAccountId,
  });
}

function parseSpaceDetailResponse(value: unknown): SpaceDetailResponse {
  const response = record(value, "Space detail response");
  exactKeys(response, ["revision", "space"], "Space detail response");
  assertRevision(response.revision);
  const space = record(response.space, "Space detail");
  const categories = array(space.categories, "Space detail categories");
  for (const category of categories) {
    parseSpaceCategorySummary(category);
  }
  const channels = array(space.channels, "Space detail channels");
  for (const channel of channels) {
    const entry = record(channel, "Space detail channel");
    if (!("categoryId" in entry)) {
      throw new Error("Space detail channel categoryId is missing");
    }
    if (entry.categoryId !== null) {
      assertCategoryId(entry.categoryId);
    }
  }
  return value as SpaceDetailResponse;
}

function parseSpaceCategoryMutationResponse(
  value: unknown,
): SpaceCategoryMutationResponse {
  const response = record(value, "Space category mutation response");
  exactKeys(
    response,
    [
      "spaceId",
      "operationId",
      "roomRevision",
      "write",
      "archived",
      "category",
    ],
    "Space category mutation response",
  );
  assertId(response.spaceId, "spaceId");
  assertId(response.operationId, "operationId");
  assertRevision(response.roomRevision);
  if (response.write !== "inserted" && response.write !== "already_applied") {
    throw new Error("Space category mutation write is invalid");
  }
  if (typeof response.archived !== "boolean") {
    throw new Error("Space category mutation archived is invalid");
  }
  parseAuthoredSpaceCategory(response.category);
  return value as SpaceCategoryMutationResponse;
}

function parseSpaceCategorySummary(value: unknown): void {
  const category = record(value, "Space category summary");
  exactKeys(
    category,
    ["categoryId", "name", "position", "allowedActions"],
    "Space category summary",
  );
  assertCategoryId(category.categoryId);
  if (typeof category.name !== "string" || !Number.isSafeInteger(category.position)) {
    throw new Error("Space category summary is invalid");
  }
  assertCategoryActions(category.allowedActions);
}

function parseAuthoredSpaceCategory(value: unknown): void {
  const category = record(value, "Authored Space category");
  exactKeys(
    category,
    ["categoryId", "name", "position", "archived"],
    "Authored Space category",
  );
  assertCategoryId(category.categoryId);
  if (
    typeof category.name !== "string" ||
    !Number.isSafeInteger(category.position) ||
    typeof category.archived !== "boolean"
  ) {
    throw new Error("Authored Space category is invalid");
  }
}

function assertChannelCategoryAssignment(
  assignment: SpaceChannelCategoryAssignment,
): void {
  const value = record(assignment, "Space channel category assignment");
  if (value.kind === "clear") {
    exactKeys(value, ["kind"], "Space channel category assignment");
    return;
  }
  if (value.kind === "set") {
    exactKeys(
      value,
      ["kind", "categoryId"],
      "Space channel category assignment",
    );
    assertCategoryId(value.categoryId);
    return;
  }
  throw new Error("Space channel category assignment kind is invalid");
}

function assertCategoryActions(value: unknown): void {
  const actions = array(value, "Space category actions");
  if (
    actions.some((action) => action !== "update" && action !== "archive") ||
    new Set(actions).size !== actions.length
  ) {
    throw new Error("Space category actions are invalid");
  }
}

function assertCategoryId(value: unknown): void {
  assertId(value, "categoryId");
}

function assertId(value: unknown, field: string): void {
  if (typeof value !== "string" || !/^[0-9a-f]{64}$/iu.test(value)) {
    throw new Error(`${field} is invalid`);
  }
}

function assertRevision(value: unknown): void {
  if (typeof value !== "string" || !/^(0|[1-9][0-9]*)$/u.test(value)) {
    throw new Error("revision is invalid");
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
    keys.some((key) => !(key in value))
  ) {
    throw new Error(`${context} shape is invalid`);
  }
}

export function getSpacesPage(
  cursor: string | null,
  limit: number,
): Promise<SpacesPageResponse> {
  return invoke<SpacesPageResponse>("get_spaces_page", { cursor, limit });
}

export function createSpace(
  name: string,
  visibility: SpaceVisibility,
  joinPolicy: SpaceJoinPolicy,
): Promise<CreateSpaceResponse> {
  return invoke<CreateSpaceResponse>("create_space", {
    name,
    visibility,
    joinPolicy,
  });
}

export function createSpaceChannel(
  spaceId: string,
  name: string,
  topic: string | null,
  position: number,
): Promise<SpaceChannelMutationResponse> {
  return invoke<SpaceChannelMutationResponse>("create_space_channel", {
    spaceId,
    name,
    topic,
    position,
  });
}

export function updateSpaceChannel(
  spaceId: string,
  channelId: string,
  expectedRoomRevision: string,
  name: string | null,
  topic: SpaceChannelTopicChange,
  position: number | null,
): Promise<SpaceChannelMutationResponse> {
  return invoke<SpaceChannelMutationResponse>("update_space_channel", {
    spaceId,
    channelId,
    expectedRoomRevision,
    name,
    topic,
    position,
  });
}

export function archiveSpaceChannel(
  spaceId: string,
  channelId: string,
  expectedRoomRevision: string,
): Promise<SpaceChannelMutationResponse> {
  return invoke<SpaceChannelMutationResponse>("archive_space_channel", {
    spaceId,
    channelId,
    expectedRoomRevision,
  });
}

export function createSpaceCategory(
  spaceId: string,
  name: string,
  position: number,
): Promise<SpaceCategoryMutationResponse> {
  return invoke<unknown>("create_space_category", {
    spaceId,
    name,
    position,
  }).then(parseSpaceCategoryMutationResponse);
}

export function updateSpaceCategory(
  spaceId: string,
  categoryId: string,
  expectedRoomRevision: string,
  name: string | null,
  position: number | null,
): Promise<SpaceCategoryMutationResponse> {
  assertCategoryId(categoryId);
  assertRevision(expectedRoomRevision);
  return invoke<unknown>("update_space_category", {
    spaceId,
    categoryId,
    expectedRoomRevision,
    name,
    position,
  }).then(parseSpaceCategoryMutationResponse);
}

export function archiveSpaceCategory(
  spaceId: string,
  categoryId: string,
  expectedRoomRevision: string,
): Promise<SpaceCategoryMutationResponse> {
  assertCategoryId(categoryId);
  assertRevision(expectedRoomRevision);
  return invoke<unknown>("archive_space_category", {
    spaceId,
    categoryId,
    expectedRoomRevision,
  }).then(parseSpaceCategoryMutationResponse);
}

export function assignSpaceChannelCategory(
  spaceId: string,
  channelId: string,
  assignment: SpaceChannelCategoryAssignment,
  expectedRoomRevision: string,
): Promise<SpaceChannelMutationResponse> {
  assertChannelCategoryAssignment(assignment);
  assertRevision(expectedRoomRevision);
  return invoke<SpaceChannelMutationResponse>("assign_space_channel_category", {
    spaceId,
    channelId,
    assignment,
    expectedRoomRevision,
  });
}

export function setSpaceAvatar(
  spaceId: string,
  expectedRoomRevision: string,
  avatarBase64: string,
): Promise<SpaceAvatarMutationResponse> {
  return invoke<SpaceAvatarMutationResponse>("set_space_avatar", {
    spaceId,
    expectedRoomRevision,
    avatarBase64,
  });
}

export function removeSpaceAvatar(
  spaceId: string,
  expectedRoomRevision: string,
): Promise<SpaceAvatarMutationResponse> {
  return invoke<SpaceAvatarMutationResponse>("remove_space_avatar", {
    spaceId,
    expectedRoomRevision,
  });
}

export function getSpaceDetail(spaceId: string): Promise<SpaceDetailResponse> {
  return invoke<unknown>("get_space_detail", { spaceId }).then(
    parseSpaceDetailResponse,
  );
}

export function getSpaceMessages(
  spaceId: string,
  channelId: string,
  cursor: string | null,
  limit: number,
): Promise<SpaceMessagesPageResponse> {
  return invoke<SpaceMessagesPageResponse>("get_space_messages", {
    spaceId,
    channelId,
    cursor,
    limit,
  });
}

export function searchSpaceMessages(
  spaceId: string,
  channelId: string,
  query: string,
  cursor: string | null,
  limit: number,
): Promise<SpaceMessageSearchPageResponse> {
  return invoke<SpaceMessageSearchPageResponse>("search_space_messages", {
    spaceId,
    channelId,
    query,
    cursor,
    limit,
  });
}

export function markSpaceChannelRead(
  spaceId: string,
  channelId: string,
  messageId: string,
  expectedRoomRevision: string,
): Promise<MarkSpaceChannelReadResponse> {
  return invoke<MarkSpaceChannelReadResponse>("mark_space_channel_read", {
    spaceId,
    channelId,
    messageId,
    expectedRoomRevision,
  });
}

export function getIncomingSpaceInvitesPage(
  cursor: string | null,
  limit: number,
): Promise<IncomingSpaceInvitesPageResponse> {
  return invoke<IncomingSpaceInvitesPageResponse>(
    "get_incoming_space_invites_page",
    { cursor, limit },
  );
}

export function getOutgoingSpaceInvitesPage(
  cursor: string | null,
  limit: number,
): Promise<OutgoingSpaceInvitesPageResponse> {
  return invoke<OutgoingSpaceInvitesPageResponse>(
    "get_outgoing_space_invites_page",
    { cursor, limit },
  );
}

export function getSpaceJoinRequests(
  spaceId: string,
  cursor: string | null,
  limit: number,
): Promise<SpaceJoinRequestsPageResponse> {
  return invoke<SpaceJoinRequestsPageResponse>("get_space_join_requests", {
    spaceId,
    cursor,
    limit,
  });
}

export function getSpaceMembers(
  spaceId: string,
  cursor: string | null,
  limit: number,
): Promise<SpaceMembersPageResponse> {
  return invoke<SpaceMembersPageResponse>("get_space_members", {
    spaceId,
    cursor,
    limit,
  });
}

export function inviteSpaceMember(
  spaceId: string,
  targetAccountId: string,
  expectedRoomRevision: string,
): Promise<SpaceGovernanceMutationResponse> {
  return invoke<SpaceGovernanceMutationResponse>("invite_space_member", {
    spaceId,
    targetAccountId,
    expectedRoomRevision,
  });
}

export function revokeSpaceInvite(
  spaceId: string,
  targetAccountId: string,
  expectedRoomRevision: string,
): Promise<SpaceGovernanceMutationResponse> {
  return invoke<SpaceGovernanceMutationResponse>("revoke_space_invite", {
    spaceId,
    targetAccountId,
    expectedRoomRevision,
  });
}

export function acceptSpaceInvite(
  spaceId: string,
  inviteOperationId: string,
): Promise<AcceptSpaceInviteResponse> {
  return invoke<AcceptSpaceInviteResponse>("accept_space_invite", {
    spaceId,
    inviteOperationId,
  });
}

export function approveSpaceJoinRequest(
  spaceId: string,
  requesterAccountId: string,
  requestNonce: string,
  expectedRoomRevision: string,
): Promise<ApproveSpaceJoinRequestResponse> {
  return invoke<ApproveSpaceJoinRequestResponse>(
    "approve_space_join_request",
    {
      spaceId,
      requesterAccountId,
      requestNonce,
      expectedRoomRevision,
    },
  );
}

export function changeSpaceGovernance(
  spaceId: string,
  expectedRoomRevision: string,
  change: SpaceGovernanceChange,
): Promise<SpaceGovernanceMutationResponse> {
  return invoke<SpaceGovernanceMutationResponse>("change_space_governance", {
    spaceId,
    expectedRoomRevision,
    change,
  });
}

export function sendSpaceMessage(
  spaceId: string,
  channelId: string,
  payload: SpaceMessageCreatePayload,
): Promise<SendSpaceMessageResponse> {
  return invoke<SendSpaceMessageResponse>("send_space_message", {
    spaceId,
    channelId,
    text: payload.text,
    mentionedAccountIds: payload.mentionedAccountIds,
    attachmentSelectionToken: payload.attachmentSelectionToken,
  });
}

export function pickSpaceAttachments(
  spaceId: string,
  channelId: string,
): Promise<SpaceAttachmentSelection | null> {
  return invoke<SpaceAttachmentSelection | null>("pick_space_attachments", {
    spaceId,
    channelId,
  });
}

export function discardSpaceAttachmentSelection(
  spaceId: string,
  channelId: string,
  selectionToken: string,
): Promise<{ discarded: boolean }> {
  return invoke<{ discarded: boolean }>("discard_space_attachment_selection", {
    spaceId,
    channelId,
    selectionToken,
  });
}

export function getSpaceAttachmentState(
  roomId: string,
  attachmentId: string,
): Promise<SpaceAttachmentStateResponse> {
  return invoke<SpaceAttachmentStateResponse>("get_space_attachment_state", {
    roomId,
    attachmentId,
  });
}

export function fetchSpaceAttachment(
  roomId: string,
  attachmentId: string,
): Promise<FetchSpaceAttachmentResponse> {
  return invoke<FetchSpaceAttachmentResponse>("fetch_space_attachment", {
    roomId,
    attachmentId,
  });
}

export function exportSpaceAttachment(
  roomId: string,
  attachmentId: string,
): Promise<ExportSpaceAttachmentResponse> {
  return invoke<ExportSpaceAttachmentResponse>("export_space_attachment", {
    roomId,
    attachmentId,
  });
}

export function applySpaceMessageAction(
  spaceId: string,
  channelId: string,
  messageId: string,
  expectedRoomRevision: string,
  action: SpaceMessageAction,
): Promise<SpaceMessageActionResponse> {
  return invoke<SpaceMessageActionResponse>("apply_space_message_action", {
    spaceId,
    channelId,
    messageId,
    expectedRoomRevision,
    action,
  });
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

export function commandErrorCode(error: unknown): string {
  if (typeof error === "object" && error !== null && "code" in error) {
    return String((error as BackendCommandError).code);
  }
  return "backend_unavailable";
}
