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
  diagnostic?: string;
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

export type SpaceVisibility = "public" | "unlisted";
export type SpaceJoinPolicy = "open" | "approval_required";
export type SpaceRole = "owner" | "admin" | "member";
export type SpaceAccess =
  | "bootstrap_required"
  | "locally_usable"
  | "denied";
export type SpaceFreshness = "current" | "catching_up_quiet" | "stale";
export interface SpaceFreshnessDiagnostic {
  lane: "bootstrap" | "room_sync";
  failure: "background_unavailable";
}
export interface SpaceUsability {
  access: SpaceAccess;
  freshness: SpaceFreshness;
  diagnostic: SpaceFreshnessDiagnostic | null;
}
export type SpaceFreshnessLifecycle =
  | "known"
  | "bootstrap_pending"
  | "locally_verified_stale"
  | "catching_up"
  | "current"
  | "degraded"
  | "unavailable"
  | "revoked";
export type SpaceFreshnessRetryAvailability =
  | "available"
  | "in_flight"
  | "cooldown"
  | "not_needed"
  | "denied"
  | "runtime_unavailable";
export interface SpaceFreshnessDiagnosticResponse {
  spaceId: string;
  lifecycle: SpaceFreshnessLifecycle;
  retry: SpaceFreshnessRetryAvailability;
}
export type SpaceFreshnessRetryOutcome =
  | "scheduled"
  | "already_in_flight"
  | "rate_limited"
  | "not_needed"
  | "denied";
export interface RetrySpaceFreshnessResponse {
  spaceId: string;
  outcome: SpaceFreshnessRetryOutcome;
}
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
  "not_started" | "pending" | "received" | "retired";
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
  usability: SpaceUsability;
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
  { kind: "unchanged" } | { kind: "set"; value: string } | { kind: "clear" };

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
  { kind: "clear" } | { kind: "set"; categoryId: string };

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
  messageAuthoring: SpaceMessageAuthoring;
  usability: SpaceUsability;
  unread: SpaceUnreadState;
  mentionUnread: SpaceUnreadState;
}

export type SpaceMessageAuthoring =
  | { kind: "ready"; expectedRoomRevision: string }
  | { kind: "denied" }
  | { kind: "device_unavailable" };

export interface SpaceDetailResponse {
  revision: string;
  space: SpaceDetail;
}

declare const validatedSpaceDetailResponseBrand: unique symbol;
export type ValidatedSpaceDetailResponse = SpaceDetailResponse & {
  readonly [validatedSpaceDetailResponseBrand]: true;
};

export interface SpaceMessageReaction {
  accountId: string;
  reaction: string;
}

export type SpaceMessageAllowedAction =
  "edit" | "delete" | "add_reaction" | "remove_reaction" | "pin" | "unpin";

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
  expectedRoomRevision: string;
  text: string | null;
  mentionedAccountIds: string[];
  attachmentSelection: SpaceAttachmentSelectionRef | null;
}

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

export interface SpaceAttachmentSelectionRef {
  selectionToken: string;
  generation: number;
}

export interface RemoveSpaceAttachmentSelectionFileResponse {
  selection: SpaceAttachmentSelection | null;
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
  durabilityState: "pending" | "replicated" | "expired" | "dead_letter" | null;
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

export type SpaceApprovalJoinRequestAction = "accept" | "deny";

export interface SpaceApprovalJoinRequest {
  requestDigest: string;
  requesterAccountId: string;
  requestedAtMs: string;
  expiresAtMs: string;
  allowedActions: SpaceApprovalJoinRequestAction[];
}

export interface SpaceApprovalJoinRequestsPageResponse {
  revision: string;
  accountId: string;
  spaceId: string;
  spaceRevision: string;
  pendingCount: string;
  intakeEpoch: string;
  records: SpaceApprovalJoinRequest[];
  nextCursor: string | null;
}

export type SpaceApprovalJoinRequestMutationWrite =
  | "inserted"
  | "already_accepted"
  | "denied"
  | "already_denied"
  | "canonical_denial_replaced"
  | "non_canonical_ignored";

export interface SpaceApprovalJoinRequestMutationResponse {
  spaceId: string;
  requestDigest: string;
  action: SpaceApprovalJoinRequestAction;
  roomRevision: string;
  write: SpaceApprovalJoinRequestMutationWrite;
}

export type SpaceMemberRole = "owner" | "admin" | "member";
export type SpaceMemberAllowedAction =
  "grant_admin" | "revoke_admin" | "transfer_ownership" | "remove" | "ban";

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

export type SpaceGovernanceMutationAction =
  | "invite"
  | "revoke_invite"
  | SpaceGovernanceChange["kind"];

export interface SpaceGovernanceMutationResponse {
  spaceId: string;
  targetAccountId: string;
  action: SpaceGovernanceMutationAction;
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
  requestNonce: string;
  grantOperationId: string;
  roomRevision: string;
  write: "inserted" | "already_approved";
}

export interface SpaceLinkExportResponse {
  linkText: string;
}

export interface SpaceLinkWriteResponse {
  linkText: string;
  roomRevision: string;
}

export interface SpaceLinkRevokeResponse {
  roomRevision: string;
}

export type SpaceJoinLinkResponse =
  | { outcome: "joined"; spaceId: string }
  | { outcome: "request_stored"; spaceId: string; resumeRef: string };

export type SpaceJoinResumeResponse =
  | { status: "pending"; spaceId: string }
  | { status: "denied"; spaceId: string }
  | { status: "closed"; spaceId: string }
  | { status: "joined"; spaceId: string };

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
const SPACE_LIST_PAGE_LIMIT = 100;
const SPACE_APPROVAL_JOIN_REQUEST_PAGE_LIMIT = 100;
const SPACE_APPROVAL_JOIN_REQUEST_PENDING_LIMIT = 1_024n;
const SPACE_DETAIL_COLLECTION_LIMIT = 500;
const SPACE_CAPABILITIES = [
  "send_messages",
  "manage_metadata",
  "manage_channels",
  "invite_members",
  "review_join_requests",
  "manage_members",
  "ban_members",
  "manage_admins",
  "transfer_ownership",
] as const;
const SPACE_ACCESS_STATES = [
  "bootstrap_required",
  "locally_usable",
  "denied",
] as const;
const SPACE_FRESHNESS_STATES = [
  "current",
  "catching_up_quiet",
  "stale",
] as const;
const SPACE_ENTITY_ACTIONS = ["update", "archive"] as const;
const SPACE_UNREAD_REASONS = [
  "incomplete_history",
  "retention_boundary",
  "cursor_unavailable",
  "incomplete_aggregate",
  "local_unavailable",
] as const;
const SPACE_AVATAR_ASSET_URL =
  /^(?:http:\/\/hub-avatar\.localhost|hub-avatar:\/\/localhost)\/v1\/([A-Za-z0-9_-]{21}[AQgw])$/;
const SPACE_LIST_CURSOR = /^0101[0-9a-f]{192}$/u;
const SPACE_APPROVAL_JOIN_REQUEST_CURSOR = /^0108[0-9a-f]{288}$/u;
const SPACE_JOIN_LINK = /^hubspace1:[A-Za-z0-9_-]+$/;
const SPACE_JOIN_RESUME_REF = /^hubspacejoin1:[A-Za-z0-9_-]{92}$/;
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

function parseSpaceAttachmentSelectionRef(
  value: unknown,
): SpaceAttachmentSelectionRef {
  const reference = record(value, "Space attachment selection ref");
  exactKeys(
    reference,
    ["selectionToken", "generation"],
    "Space attachment selection ref",
  );
  assertSpaceAttachmentSelectionToken(reference.selectionToken);
  assertU32(reference.generation, "Space attachment selection ref generation");
  return {
    selectionToken: reference.selectionToken,
    generation: reference.generation,
  };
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

function assertSpaceJoinLink(value: unknown): asserts value is string {
  if (
    typeof value !== "string" ||
    value.length > 8_192 ||
    !SPACE_JOIN_LINK.test(value)
  ) {
    throw new Error("Space join link is invalid");
  }
}

function assertSpaceJoinResumeRef(value: unknown): asserts value is string {
  if (typeof value !== "string" || !SPACE_JOIN_RESUME_REF.test(value)) {
    throw new Error("Space join resume ref is invalid");
  }
}

function parseSpaceLinkExportResponse(value: unknown): SpaceLinkExportResponse {
  const response = record(value, "Space link export response");
  exactKeys(response, ["linkText"], "Space link export response");
  assertSpaceJoinLink(response.linkText);
  return { linkText: response.linkText };
}

function parseSpaceLinkWriteResponse(value: unknown): SpaceLinkWriteResponse {
  const response = record(value, "Space link write response");
  exactKeys(
    response,
    ["linkText", "roomRevision"],
    "Space link write response",
  );
  assertSpaceJoinLink(response.linkText);
  assertCanonicalU64(response.roomRevision, "Space link roomRevision");
  return {
    linkText: response.linkText,
    roomRevision: response.roomRevision,
  };
}

function parseSpaceLinkRevokeResponse(value: unknown): SpaceLinkRevokeResponse {
  const response = record(value, "Space link revoke response");
  exactKeys(response, ["roomRevision"], "Space link revoke response");
  assertCanonicalU64(response.roomRevision, "Space link roomRevision");
  return { roomRevision: response.roomRevision };
}

function parseSpaceJoinLinkResponse(value: unknown): SpaceJoinLinkResponse {
  const response = record(value, "Space join response");
  if (response.outcome === "joined") {
    exactKeys(response, ["outcome", "spaceId"], "Space join response");
    assertAuthorityId(response.spaceId, "Space join spaceId");
    return { outcome: "joined", spaceId: response.spaceId };
  }
  if (response.outcome === "request_stored") {
    exactKeys(
      response,
      ["outcome", "spaceId", "resumeRef"],
      "Space join response",
    );
    assertAuthorityId(response.spaceId, "Space join spaceId");
    assertSpaceJoinResumeRef(response.resumeRef);
    return {
      outcome: "request_stored",
      spaceId: response.spaceId,
      resumeRef: response.resumeRef,
    };
  }
  throw new Error("Space join response outcome is invalid");
}

function parseSpaceJoinResumeResponse(value: unknown): SpaceJoinResumeResponse {
  const response = record(value, "Space join resume response");
  exactKeys(response, ["status", "spaceId"], "Space join resume response");
  if (
    response.status !== "pending" &&
    response.status !== "denied" &&
    response.status !== "closed" &&
    response.status !== "joined"
  ) {
    throw new Error("Space join resume status is invalid");
  }
  assertAuthorityId(response.spaceId, "Space join resume spaceId");
  return { status: response.status, spaceId: response.spaceId };
}

export function parseSpaceFreshnessDiagnosticResponse(
  value: unknown,
): SpaceFreshnessDiagnosticResponse {
  const response = record(value, "Space freshness diagnostic response");
  exactKeys(
    response,
    ["spaceId", "lifecycle", "retry"],
    "Space freshness diagnostic response",
  );
  assertAuthorityId(response.spaceId, "Space freshness diagnostic spaceId");
  assertClosedValue(
    response.lifecycle,
    [
      "known",
      "bootstrap_pending",
      "locally_verified_stale",
      "catching_up",
      "current",
      "degraded",
      "unavailable",
      "revoked",
    ],
    "Space freshness diagnostic lifecycle",
  );
  assertClosedValue(
    response.retry,
    [
      "available",
      "in_flight",
      "cooldown",
      "not_needed",
      "denied",
      "runtime_unavailable",
    ],
    "Space freshness diagnostic retry",
  );
  return {
    spaceId: response.spaceId,
    lifecycle: response.lifecycle,
    retry: response.retry,
  } as SpaceFreshnessDiagnosticResponse;
}

export function parseRetrySpaceFreshnessResponse(
  value: unknown,
): RetrySpaceFreshnessResponse {
  const response = record(value, "Space freshness retry response");
  exactKeys(
    response,
    ["spaceId", "outcome"],
    "Space freshness retry response",
  );
  assertAuthorityId(response.spaceId, "Space freshness retry spaceId");
  assertClosedValue(
    response.outcome,
    ["scheduled", "already_in_flight", "rate_limited", "not_needed", "denied"],
    "Space freshness retry outcome",
  );
  return {
    spaceId: response.spaceId,
    outcome: response.outcome,
  } as RetrySpaceFreshnessResponse;
}

/** Returns an exact process-local avatar handle, or `null` for untrusted input. */
export function spaceAvatarAssetUrl(assetUrl: string | null): string | null {
  return assetUrl !== null && SPACE_AVATAR_ASSET_URL.test(assetUrl)
    ? assetUrl
    : null;
}

export function parseSpacesPageResponse(value: unknown): SpacesPageResponse {
  const response = record(value, "Spaces page response");
  exactKeys(
    response,
    ["revision", "accountId", "spaces", "nextCursor"],
    "Spaces page response",
  );
  assertCanonicalU64(response.revision, "Spaces page revision");
  assertAuthorityId(response.accountId, "Spaces page accountId");
  const spaces = array(response.spaces, "Spaces page entries");
  if (spaces.length > SPACE_LIST_PAGE_LIMIT) {
    throw new Error("Spaces page entries are invalid");
  }
  for (const entry of spaces) parseSpaceSummary(entry);
  assertCanonicalOrder(
    spaces as Array<{ spaceId: string }>,
    (left, right) => compareId(left.spaceId, right.spaceId),
    "Spaces page entries",
  );
  if (
    response.nextCursor !== null &&
    (typeof response.nextCursor !== "string" ||
      !SPACE_LIST_CURSOR.test(response.nextCursor))
  ) {
    throw new Error("Spaces page nextCursor is invalid");
  }
  return value as SpacesPageResponse;
}

/** Validates the complete safe approval-intake projection at the IPC boundary. */
export function parseSpaceApprovalJoinRequestsPageResponse(
  value: unknown,
  expectedSpaceId?: string,
): SpaceApprovalJoinRequestsPageResponse {
  const response = record(value, "Space approval join requests response");
  exactKeys(
    response,
    [
      "revision",
      "accountId",
      "spaceId",
      "spaceRevision",
      "pendingCount",
      "intakeEpoch",
      "records",
      "nextCursor",
    ],
    "Space approval join requests response",
  );
  assertCanonicalU64(response.revision, "Space approval join requests revision");
  assertAuthorityId(response.accountId, "Space approval join requests accountId");
  assertAuthorityId(response.spaceId, "Space approval join requests spaceId");
  if (expectedSpaceId !== undefined && response.spaceId !== expectedSpaceId) {
    throw new Error("Space approval join requests spaceId is invalid");
  }
  assertCanonicalU64(
    response.spaceRevision,
    "Space approval join requests spaceRevision",
  );
  assertCanonicalU64(
    response.pendingCount,
    "Space approval join requests pendingCount",
  );
  assertCanonicalU64(
    response.intakeEpoch,
    "Space approval join requests intakeEpoch",
  );
  const records = array(response.records, "Space approval join request records");
  if (
    records.length > SPACE_APPROVAL_JOIN_REQUEST_PAGE_LIMIT ||
    BigInt(response.pendingCount) > SPACE_APPROVAL_JOIN_REQUEST_PENDING_LIMIT ||
    BigInt(response.pendingCount) < BigInt(records.length)
  ) {
    throw new Error("Space approval join request records are invalid");
  }
  for (const entry of records) parseSpaceApprovalJoinRequest(entry);
  assertCanonicalOrder(
    records as Array<{ requestDigest: string }>,
    (left, right) => compareId(left.requestDigest, right.requestDigest),
    "Space approval join request records",
  );
  if (
    response.nextCursor !== null &&
    (typeof response.nextCursor !== "string" ||
      !SPACE_APPROVAL_JOIN_REQUEST_CURSOR.test(response.nextCursor))
  ) {
    throw new Error("Space approval join requests nextCursor is invalid");
  }
  if (response.pendingCount === "0" && response.nextCursor !== null) {
    throw new Error("Space approval join requests nextCursor is invalid");
  }
  return value as SpaceApprovalJoinRequestsPageResponse;
}

function parseSpaceApprovalJoinRequest(value: unknown): void {
  const request = record(value, "Space approval join request");
  exactKeys(
    request,
    [
      "requestDigest",
      "requesterAccountId",
      "requestedAtMs",
      "expiresAtMs",
      "allowedActions",
    ],
    "Space approval join request",
  );
  assertAuthorityId(request.requestDigest, "Space approval join request requestDigest");
  assertAuthorityId(
    request.requesterAccountId,
    "Space approval join request requesterAccountId",
  );
  assertCanonicalU64(request.requestedAtMs, "Space approval join request requestedAtMs");
  assertCanonicalU64(request.expiresAtMs, "Space approval join request expiresAtMs");
  if (
    request.requestedAtMs === "0" ||
    BigInt(request.expiresAtMs) <= BigInt(request.requestedAtMs)
  ) {
    throw new Error("Space approval join request time is invalid");
  }
  const actions = array(
    request.allowedActions,
    "Space approval join request allowedActions",
  );
  assertClosedUniqueOrdered(
    actions,
    ["accept", "deny"],
    "Space approval join request allowedActions",
  );
  if (actions.length !== 2) {
    throw new Error("Space approval join request allowedActions is invalid");
  }
}

type SpaceApprovalJoinRequestSnapshot = Readonly<{
  spaceId: string;
  requestDigest: string;
  expectedRoomRevision: string;
  action: SpaceApprovalJoinRequestAction;
}>;

function approvalJoinRequestSnapshot(
  spaceId: string,
  requestDigest: string,
  expectedRoomRevision: string,
  action: SpaceApprovalJoinRequestAction,
): SpaceApprovalJoinRequestSnapshot {
  assertAuthorityId(spaceId, "spaceId");
  assertAuthorityId(requestDigest, "requestDigest");
  assertCanonicalU64(expectedRoomRevision, "expectedRoomRevision");
  return Object.freeze({ spaceId, requestDigest, expectedRoomRevision, action });
}

function parseSpaceApprovalJoinRequestMutationResponse(
  value: unknown,
  request: SpaceApprovalJoinRequestSnapshot,
): SpaceApprovalJoinRequestMutationResponse {
  const response = record(value, "Space approval join request mutation response");
  exactKeys(
    response,
    [
      "spaceId",
      "requestDigest",
      "action",
      "roomRevision",
      "write",
    ],
    "Space approval join request mutation response",
  );
  assertAuthorityId(response.spaceId, "Space approval join request mutation spaceId");
  assertAuthorityId(
    response.requestDigest,
    "Space approval join request mutation requestDigest",
  );
  assertClosedValue(
    response.action,
    ["accept", "deny"],
    "Space approval join request mutation action",
  );
  assertCanonicalU64(
    response.roomRevision,
    "Space approval join request mutation roomRevision",
  );
  const writes =
    request.action === "accept"
      ? ["inserted", "already_accepted"]
      : [
          "denied",
          "already_denied",
          "canonical_denial_replaced",
          "non_canonical_ignored",
        ];
  assertClosedValue(
    response.write,
    writes,
    "Space approval join request mutation write",
  );
  if (
    response.spaceId !== request.spaceId ||
    response.requestDigest !== request.requestDigest ||
    response.action !== request.action
  ) {
    throw new Error("Space approval join request mutation scope is invalid");
  }
  return value as SpaceApprovalJoinRequestMutationResponse;
}

type SpaceJoinApprovalSnapshot = Readonly<{
  spaceId: string;
  requesterAccountId: string;
  requestNonce: string;
  expectedRoomRevision: string;
}>;

function spaceJoinApprovalSnapshot(
  spaceId: string,
  requesterAccountId: string,
  requestNonce: string,
  expectedRoomRevision: string,
): SpaceJoinApprovalSnapshot {
  assertAuthorityId(spaceId, "spaceId");
  assertAuthorityId(requesterAccountId, "requesterAccountId");
  assertAuthorityId(requestNonce, "requestNonce");
  assertCanonicalU64(expectedRoomRevision, "expectedRoomRevision");
  return Object.freeze({ spaceId, requesterAccountId, requestNonce, expectedRoomRevision });
}

function parseApproveSpaceJoinRequestResponse(
  value: unknown,
  request: SpaceJoinApprovalSnapshot,
): ApproveSpaceJoinRequestResponse {
  const response = record(value, "Approve Space join request response");
  exactKeys(
    response,
    [
      "spaceId",
      "requesterAccountId",
      "requestNonce",
      "grantOperationId",
      "roomRevision",
      "write",
    ],
    "Approve Space join request response",
  );
  assertAuthorityId(response.spaceId, "Approve Space join request spaceId");
  assertAuthorityId(
    response.requesterAccountId,
    "Approve Space join request requesterAccountId",
  );
  assertAuthorityId(response.requestNonce, "Approve Space join request requestNonce");
  assertAuthorityId(
    response.grantOperationId,
    "Approve Space join request grantOperationId",
  );
  assertCanonicalU64(response.roomRevision, "Approve Space join request roomRevision");
  assertClosedValue(
    response.write,
    ["inserted", "already_approved"],
    "Approve Space join request write",
  );
  if (
    response.spaceId !== request.spaceId ||
    response.requesterAccountId !== request.requesterAccountId ||
    response.requestNonce !== request.requestNonce ||
    (response.write === "inserted" &&
      BigInt(response.roomRevision) <= BigInt(request.expectedRoomRevision))
  ) {
    throw new Error("Approve Space join request scope is invalid");
  }
  return value as ApproveSpaceJoinRequestResponse;
}

type SpaceGovernanceMutationSnapshot = Readonly<{
  spaceId: string;
  targetAccountId: string;
  expectedRoomRevision: string;
  action: SpaceGovernanceMutationAction;
}>;

const SPACE_GOVERNANCE_MUTATION_ACTIONS = [
  "invite",
  "revoke_invite",
  "grant_admin",
  "revoke_admin",
  "transfer_ownership",
  "remove",
  "ban",
] as const satisfies readonly SpaceGovernanceMutationAction[];

function governanceMutationSnapshot(
  spaceId: string,
  targetAccountId: string,
  expectedRoomRevision: string,
  action: SpaceGovernanceMutationAction,
): SpaceGovernanceMutationSnapshot {
  assertAuthorityId(spaceId, "spaceId");
  assertAuthorityId(targetAccountId, "targetAccountId");
  assertCanonicalU64(expectedRoomRevision, "expectedRoomRevision");
  assertClosedValue(action, SPACE_GOVERNANCE_MUTATION_ACTIONS, "action");
  return Object.freeze({ spaceId, targetAccountId, expectedRoomRevision, action });
}

function governanceChangeSnapshot(
  spaceId: string,
  expectedRoomRevision: string,
  change: SpaceGovernanceChange,
): Readonly<{
  spaceId: string;
  expectedRoomRevision: string;
  change: SpaceGovernanceChange;
  response: SpaceGovernanceMutationSnapshot;
}> {
  const input = record(change, "Space governance change");
  exactKeys(
    input,
    ["kind", "targetAccountId"],
    "Space governance change",
  );
  assertClosedValue(input.kind, SPACE_GOVERNANCE_MUTATION_ACTIONS.slice(2), "kind");
  assertAuthorityId(input.targetAccountId, "targetAccountId");
  const action = input.kind as SpaceGovernanceChange["kind"];
  const normalizedChange = Object.freeze({
    kind: action,
    targetAccountId: input.targetAccountId,
  }) as SpaceGovernanceChange;
  return Object.freeze({
    spaceId,
    expectedRoomRevision,
    change: normalizedChange,
    response: governanceMutationSnapshot(
      spaceId,
      input.targetAccountId,
      expectedRoomRevision,
      action,
    ),
  });
}

function parseSpaceGovernanceMutationResponse(
  value: unknown,
  request: SpaceGovernanceMutationSnapshot,
): SpaceGovernanceMutationResponse {
  const response = record(value, "Space governance mutation response");
  exactKeys(
    response,
    [
      "spaceId",
      "targetAccountId",
      "action",
      "operationId",
      "roomRevision",
      "write",
    ],
    "Space governance mutation response",
  );
  assertAuthorityId(response.spaceId, "Space governance mutation spaceId");
  assertAuthorityId(
    response.targetAccountId,
    "Space governance mutation targetAccountId",
  );
  assertClosedValue(
    response.action,
    SPACE_GOVERNANCE_MUTATION_ACTIONS,
    "Space governance mutation action",
  );
  if (response.operationId !== null) {
    assertAuthorityId(response.operationId, "Space governance mutation operationId");
  }
  assertCanonicalU64(
    response.roomRevision,
    "Space governance mutation roomRevision",
  );
  assertClosedValue(
    response.write,
    ["inserted", "no_change"],
    "Space governance mutation write",
  );
  const write = response.write === "inserted" ? "inserted" : "no_change";
  const responseRevision = BigInt(response.roomRevision);
  const expectedRevision = BigInt(request.expectedRoomRevision);
  const operationIdMatchesWrite =
    write === "inserted"
      ? response.operationId !== null && responseRevision > expectedRevision
      : responseRevision >= expectedRevision &&
        (request.action === "invite"
          ? response.operationId !== null
          : response.operationId === null);
  if (
    response.spaceId !== request.spaceId ||
    response.targetAccountId !== request.targetAccountId ||
    response.action !== request.action ||
    !operationIdMatchesWrite
  ) {
    throw new Error("Space governance mutation scope is invalid");
  }
  return {
    spaceId: response.spaceId,
    targetAccountId: response.targetAccountId,
    action: response.action,
    operationId: response.operationId,
    roomRevision: response.roomRevision,
    write,
  };
}

function parseSpaceSummary(value: unknown): SpaceSummary {
  const space = record(value, "Space summary");
  exactKeys(
    space,
    [
      "spaceId",
      "revision",
      "name",
      "avatarAsset",
      "visibility",
      "joinPolicy",
      "role",
      "usability",
      "unread",
      "mentionUnread",
    ],
    "Space summary",
  );
  assertAuthorityId(space.spaceId, "Space summary spaceId");
  assertCanonicalU64(space.revision, "Space summary revision");
  assertBoundedText(space.name, 128, false, "Space summary name");
  if (
    space.avatarAsset !== null &&
    (typeof space.avatarAsset !== "string" ||
      spaceAvatarAssetUrl(space.avatarAsset) === null)
  ) {
    throw new Error("Space summary avatarAsset is invalid");
  }
  assertClosedValue(
    space.visibility,
    ["public", "unlisted"],
    "Space summary visibility",
  );
  assertClosedValue(
    space.joinPolicy,
    ["open", "approval_required"],
    "Space summary joinPolicy",
  );
  assertClosedValue(
    space.role,
    ["owner", "admin", "member"],
    "Space summary role",
  );
  parseSpaceUsability(space.usability);
  parseSpaceUnreadState(space.unread, "Space summary unread");
  parseSpaceUnreadState(space.mentionUnread, "Space summary mentionUnread");
  return value as SpaceSummary;
}

export function parseSpaceDetailResponse(
  value: unknown,
): ValidatedSpaceDetailResponse {
  const response = record(value, "Space detail response");
  exactKeys(response, ["revision", "space"], "Space detail response");
  assertCanonicalU64(response.revision, "response revision");
  const space = record(response.space, "Space detail");
  exactKeys(
    space,
    [
      "spaceId",
      "revision",
      "name",
      "avatarAsset",
      "visibility",
      "joinPolicy",
      "role",
      "isMember",
      "isBanned",
      "categories",
      "channels",
      "capabilities",
      "messageAuthoring",
      "usability",
      "unread",
      "mentionUnread",
    ],
    "Space detail",
  );
  assertAuthorityId(space.spaceId, "spaceId");
  assertCanonicalU64(space.revision, "Space revision");
  assertBoundedText(space.name, 128, false, "Space name");
  if (
    space.avatarAsset !== null &&
    (typeof space.avatarAsset !== "string" ||
      spaceAvatarAssetUrl(space.avatarAsset) === null)
  ) {
    throw new Error("Space avatarAsset is invalid");
  }
  assertClosedValue(
    space.visibility,
    ["public", "unlisted"],
    "Space visibility",
  );
  assertClosedValue(
    space.joinPolicy,
    ["open", "approval_required"],
    "Space joinPolicy",
  );
  assertClosedValue(space.role, ["owner", "admin", "member"], "Space role");
  assertBoolean(space.isMember, "Space isMember");
  assertBoolean(space.isBanned, "Space isBanned");

  const categories = array(space.categories, "Space detail categories");
  assertCollectionLimit(categories, "Space detail categories");
  const categoryOrder = new Map<string, number>();
  const entityIds = new Set<string>([space.spaceId as string]);
  for (const category of categories) {
    const entry = parseSpaceDetailCategory(category);
    assertUniqueEntityId(entry.categoryId, entityIds);
    categoryOrder.set(entry.categoryId, categoryOrder.size);
  }
  assertCanonicalOrder(
    categories as Array<{ categoryId: string; position: number }>,
    (left, right) =>
      left.position - right.position ||
      compareId(left.categoryId, right.categoryId),
    "Space detail categories",
  );

  const channels = array(space.channels, "Space detail channels");
  assertCollectionLimit(channels, "Space detail channels");
  for (const channel of channels) {
    const entry = parseSpaceDetailChannel(channel, categoryOrder);
    assertUniqueEntityId(entry.channelId, entityIds);
  }
  assertCanonicalOrder(
    channels as Array<{
      channelId: string;
      position: number;
      categoryId: string | null;
    }>,
    (left, right) =>
      channelCategoryOrder(left.categoryId, categoryOrder) -
        channelCategoryOrder(right.categoryId, categoryOrder) ||
      left.position - right.position ||
      compareId(left.channelId, right.channelId),
    "Space detail channels",
  );

  assertClosedUniqueOrdered(
    space.capabilities,
    SPACE_CAPABILITIES,
    "Space capabilities",
  );
  parseSpaceMessageAuthoring(space.messageAuthoring);
  parseSpaceUsability(space.usability);
  parseSpaceUnreadState(space.unread, "Space unread");
  parseSpaceUnreadState(space.mentionUnread, "Space mentionUnread");
  return value as ValidatedSpaceDetailResponse;
}

function parseSpaceUsability(value: unknown): SpaceUsability {
  const usability = record(value, "Space usability");
  exactKeys(
    usability,
    ["access", "freshness", "diagnostic"],
    "Space usability",
  );
  assertClosedValue(usability.access, SPACE_ACCESS_STATES, "Space access");
  assertClosedValue(
    usability.freshness,
    SPACE_FRESHNESS_STATES,
    "Space freshness",
  );
  if (usability.diagnostic !== null) {
    const diagnostic = record(
      usability.diagnostic,
      "Space freshness diagnostic",
    );
    exactKeys(
      diagnostic,
      ["lane", "failure"],
      "Space freshness diagnostic",
    );
    assertClosedValue(
      diagnostic.lane,
      ["bootstrap", "room_sync"],
      "Space freshness diagnostic lane",
    );
    assertClosedValue(
      diagnostic.failure,
      ["background_unavailable"],
      "Space freshness diagnostic failure",
    );
  }
  return usability as unknown as SpaceUsability;
}

function parseSpaceMessageAuthoring(value: unknown): SpaceMessageAuthoring {
  const authoring = record(value, "Space message authoring");
  assertClosedValue(
    authoring.kind,
    ["ready", "denied", "device_unavailable"],
    "Space message authoring kind",
  );
  if (authoring.kind === "ready") {
    exactKeys(
      authoring,
      ["kind", "expectedRoomRevision"],
      "Space message authoring",
    );
    assertCanonicalU64(
      authoring.expectedRoomRevision,
      "Space message authoring revision",
    );
  } else {
    exactKeys(authoring, ["kind"], "Space message authoring");
  }
  return authoring as unknown as SpaceMessageAuthoring;
}

function parseSpaceDetailCategory(value: unknown): {
  categoryId: string;
  position: number;
} {
  const category = record(value, "Space detail category");
  exactKeys(
    category,
    ["categoryId", "name", "position", "allowedActions"],
    "Space detail category",
  );
  assertAuthorityId(category.categoryId, "categoryId");
  assertBoundedText(category.name, 100, false, "Space category name");
  assertU32(category.position, "Space category position");
  assertClosedUniqueOrdered(
    category.allowedActions,
    SPACE_ENTITY_ACTIONS,
    "Space category actions",
  );
  return category as { categoryId: string; position: number };
}

function parseSpaceDetailChannel(
  value: unknown,
  categoryOrder: ReadonlyMap<string, number>,
): { channelId: string; position: number; categoryId: string | null } {
  const channel = record(value, "Space detail channel");
  exactKeys(
    channel,
    [
      "channelId",
      "kind",
      "name",
      "topic",
      "position",
      "categoryId",
      "archived",
      "allowedActions",
      "unread",
      "mentionUnread",
    ],
    "Space detail channel",
  );
  assertAuthorityId(channel.channelId, "channelId");
  assertClosedValue(channel.kind, ["text"], "Space channel kind");
  assertBoundedText(channel.name, 100, false, "Space channel name");
  if (channel.topic !== null) {
    assertBoundedText(channel.topic, 1_024, true, "Space channel topic");
  }
  assertU32(channel.position, "Space channel position");
  if (
    channel.categoryId !== null &&
    (typeof channel.categoryId !== "string" ||
      !categoryOrder.has(channel.categoryId))
  ) {
    throw new Error("Space channel categoryId is invalid");
  }
  if (channel.archived !== false) {
    throw new Error("Space detail channel archived is invalid");
  }
  assertClosedUniqueOrdered(
    channel.allowedActions,
    SPACE_ENTITY_ACTIONS,
    "Space channel actions",
  );
  parseSpaceUnreadState(channel.unread, "Space channel unread");
  parseSpaceUnreadState(channel.mentionUnread, "Space channel mentionUnread");
  return channel as {
    channelId: string;
    position: number;
    categoryId: string | null;
  };
}

function parseSpaceUnreadState(value: unknown, context: string): void {
  const unread = record(value, context);
  if (unread.kind === "none") {
    exactKeys(unread, ["kind"], context);
    return;
  }
  if (unread.kind === "exact") {
    exactKeys(unread, ["kind", "count"], context);
    assertU32(unread.count, `${context} count`, true);
    return;
  }
  if (unread.kind === "marker_only" || unread.kind === "unknown") {
    exactKeys(unread, ["kind", "reason"], context);
    assertClosedValue(unread.reason, SPACE_UNREAD_REASONS, `${context} reason`);
    return;
  }
  throw new Error(`${context} kind is invalid`);
}

function assertAuthorityId(
  value: unknown,
  field: string,
): asserts value is string {
  if (
    typeof value !== "string" ||
    !/^[0-9a-f]{64}$/u.test(value) ||
    /^0{64}$/u.test(value)
  ) {
    throw new Error(`${field} is invalid`);
  }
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

function assertBoundedText(
  value: unknown,
  maxBytes: number,
  allowEmpty: boolean,
  field: string,
): asserts value is string {
  if (
    typeof value !== "string" ||
    (!allowEmpty && value.length === 0) ||
    value.trim() !== value ||
    /\p{Cc}/u.test(value) ||
    new TextEncoder().encode(value).length > maxBytes
  ) {
    throw new Error(`${field} is invalid`);
  }
}

function assertBoolean(
  value: unknown,
  field: string,
): asserts value is boolean {
  if (typeof value !== "boolean") throw new Error(`${field} is invalid`);
}

function assertClosedValue(
  value: unknown,
  allowed: readonly string[],
  field: string,
): asserts value is string {
  if (typeof value !== "string" || !allowed.includes(value)) {
    throw new Error(`${field} is invalid`);
  }
}

function assertClosedUniqueOrdered(
  value: unknown,
  allowed: readonly string[],
  field: string,
): void {
  const values = array(value, field);
  let previous = -1;
  const seen = new Set<unknown>();
  for (const entry of values) {
    const index = allowed.indexOf(entry as string);
    if (
      typeof entry !== "string" ||
      index < 0 ||
      seen.has(entry) ||
      index <= previous
    ) {
      throw new Error(`${field} is invalid`);
    }
    seen.add(entry);
    previous = index;
  }
}

function assertCollectionLimit(value: readonly unknown[], field: string): void {
  if (value.length > SPACE_DETAIL_COLLECTION_LIMIT)
    throw new Error(`${field} is invalid`);
}

function assertUniqueEntityId(value: string, seen: Set<string>): void {
  if (seen.has(value)) {
    throw new Error("Space detail entity IDs are invalid");
  }
  seen.add(value);
}

function channelCategoryOrder(
  categoryId: string | null,
  categoryOrder: ReadonlyMap<string, number>,
): number {
  return categoryId === null
    ? categoryOrder.size
    : categoryOrder.get(categoryId)!;
}

function compareId(left: string, right: string): number {
  return left < right ? -1 : left > right ? 1 : 0;
}

function assertCanonicalOrder<T>(
  values: readonly T[],
  compare: (left: T, right: T) => number,
  field: string,
): void {
  for (let index = 1; index < values.length; index += 1) {
    if (compare(values[index - 1]!, values[index]!) >= 0) {
      throw new Error(`${field} order is invalid`);
    }
  }
}

function parseSpaceCategoryMutationResponse(
  value: unknown,
): SpaceCategoryMutationResponse {
  const response = record(value, "Space category mutation response");
  exactKeys(
    response,
    ["spaceId", "operationId", "roomRevision", "write", "archived", "category"],
    "Space category mutation response",
  );
  assertAuthorityId(response.spaceId, "spaceId");
  assertAuthorityId(response.operationId, "operationId");
  assertCanonicalU64(
    response.roomRevision,
    "Space category mutation roomRevision",
  );
  const write = parseSpaceChannelWrite(
    response.write,
    "Space category mutation write",
  );
  assertBoolean(response.archived, "Space category mutation archived");
  const category = parseAuthoredSpaceCategory(response.category);
  return {
    spaceId: response.spaceId,
    operationId: response.operationId,
    roomRevision: response.roomRevision,
    write,
    archived: response.archived,
    category,
  };
}

/** Validates every channel-authoring command response at the IPC boundary. */
export function parseSpaceChannelMutationResponse(
  value: unknown,
): SpaceChannelMutationResponse {
  const response = record(value, "Space channel mutation response");
  exactKeys(
    response,
    ["spaceId", "operationId", "roomRevision", "write", "archived", "channel"],
    "Space channel mutation response",
  );
  assertAuthorityId(response.spaceId, "spaceId");
  assertAuthorityId(response.operationId, "operationId");
  assertCanonicalU64(
    response.roomRevision,
    "Space channel mutation roomRevision",
  );
  const write = parseSpaceChannelWrite(
    response.write,
    "Space channel mutation write",
  );
  assertBoolean(response.archived, "Space channel mutation archived");
  const channel = parseAuthoredSpaceChannel(response.channel);
  if (response.archived !== channel.archived) {
    throw new Error("Space channel mutation archived is invalid");
  }
  return {
    spaceId: response.spaceId,
    operationId: response.operationId,
    roomRevision: response.roomRevision,
    write,
    archived: response.archived,
    channel,
  };
}

function parseSpaceChannelWrite(
  value: unknown,
  field: string,
): SpaceChannelMutationResponse["write"] {
  if (value === "inserted" || value === "already_applied") return value;
  throw new Error(`${field} is invalid`);
}

function parseSpaceCategorySummary(value: unknown): void {
  const category = record(value, "Space category summary");
  exactKeys(
    category,
    ["categoryId", "name", "position", "allowedActions"],
    "Space category summary",
  );
  assertCategoryId(category.categoryId);
  if (
    typeof category.name !== "string" ||
    !Number.isSafeInteger(category.position)
  ) {
    throw new Error("Space category summary is invalid");
  }
  assertCategoryActions(category.allowedActions);
}

function parseAuthoredSpaceCategory(value: unknown): AuthoredSpaceCategory {
  const category = record(value, "Authored Space category");
  exactKeys(
    category,
    ["categoryId", "name", "position", "archived"],
    "Authored Space category",
  );
  assertAuthorityId(category.categoryId, "categoryId");
  assertBoundedText(category.name, 100, false, "Authored Space category name");
  assertU32(category.position, "Authored Space category position");
  assertBoolean(category.archived, "Authored Space category archived");
  return {
    categoryId: category.categoryId,
    name: category.name,
    position: category.position,
    archived: category.archived,
  };
}

function parseAuthoredSpaceChannel(value: unknown): AuthoredSpaceChannel {
  const channel = record(value, "Authored Space channel");
  exactKeys(
    channel,
    ["channelId", "kind", "name", "topic", "position", "archived"],
    "Authored Space channel",
  );
  assertAuthorityId(channel.channelId, "channelId");
  assertClosedValue(channel.kind, ["text"], "Authored Space channel kind");
  assertBoundedText(channel.name, 100, false, "Authored Space channel name");
  const topic = channel.topic;
  if (topic !== null) {
    assertBoundedText(topic, 1_024, false, "Authored Space channel topic");
  }
  assertU32(channel.position, "Authored Space channel position");
  assertBoolean(channel.archived, "Authored Space channel archived");
  return {
    channelId: channel.channelId,
    kind: "text",
    name: channel.name,
    topic,
    position: channel.position,
    archived: channel.archived,
  };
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
  assertAuthorityId(value, "categoryId");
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

export function getSpacesPage(
  cursor: string | null,
  limit: number,
): Promise<SpacesPageResponse> {
  return invoke<unknown>("get_spaces_page", { cursor, limit }).then(
    parseSpacesPageResponse,
  );
}

export function exportOpenSpaceLink(
  spaceId: string,
): Promise<SpaceLinkExportResponse> {
  return invoke<unknown>("export_open_space_link", { spaceId }).then(
    parseSpaceLinkExportResponse,
  );
}

export function createApprovalSpaceLink(
  spaceId: string,
  expectedRoomRevision: string,
): Promise<SpaceLinkWriteResponse> {
  return invoke<unknown>("create_approval_space_link", {
    spaceId,
    expectedRoomRevision,
  }).then(parseSpaceLinkWriteResponse);
}

export function rotateApprovalSpaceLink(
  spaceId: string,
  expectedRoomRevision: string,
): Promise<SpaceLinkWriteResponse> {
  return invoke<unknown>("rotate_approval_space_link", {
    spaceId,
    expectedRoomRevision,
  }).then(parseSpaceLinkWriteResponse);
}

export function revokeApprovalSpaceLink(
  spaceId: string,
  expectedRoomRevision: string,
): Promise<SpaceLinkRevokeResponse> {
  return invoke<unknown>("revoke_approval_space_link", {
    spaceId,
    expectedRoomRevision,
  }).then(parseSpaceLinkRevokeResponse);
}

export function joinSpaceLink(linkText: string): Promise<SpaceJoinLinkResponse> {
  return invoke<unknown>("join_space_link", { linkText }).then(
    parseSpaceJoinLinkResponse,
  );
}

export function resumeSpaceApprovalJoin(
  resumeRef: string,
): Promise<SpaceJoinResumeResponse> {
  return invoke<unknown>("resume_space_approval_join", { resumeRef }).then(
    parseSpaceJoinResumeResponse,
  );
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
  return invoke<unknown>("create_space_channel", {
    spaceId,
    name,
    topic,
    position,
  }).then(parseSpaceChannelMutationResponse);
}

export function updateSpaceChannel(
  spaceId: string,
  channelId: string,
  expectedRoomRevision: string,
  name: string | null,
  topic: SpaceChannelTopicChange,
  position: number | null,
): Promise<SpaceChannelMutationResponse> {
  return invoke<unknown>("update_space_channel", {
    spaceId,
    channelId,
    expectedRoomRevision,
    name,
    topic,
    position,
  }).then(parseSpaceChannelMutationResponse);
}

export function archiveSpaceChannel(
  spaceId: string,
  channelId: string,
  expectedRoomRevision: string,
): Promise<SpaceChannelMutationResponse> {
  return invoke<unknown>("archive_space_channel", {
    spaceId,
    channelId,
    expectedRoomRevision,
  }).then(parseSpaceChannelMutationResponse);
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
  assertCanonicalU64(expectedRoomRevision, "expectedRoomRevision");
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
  assertCanonicalU64(expectedRoomRevision, "expectedRoomRevision");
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
  assertCanonicalU64(expectedRoomRevision, "expectedRoomRevision");
  return invoke<unknown>("assign_space_channel_category", {
    spaceId,
    channelId,
    assignment,
    expectedRoomRevision,
  }).then(parseSpaceChannelMutationResponse);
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

export function getSpaceDetail(
  spaceId: string,
): Promise<ValidatedSpaceDetailResponse> {
  return invoke<unknown>("get_space_detail", { spaceId }).then(
    parseSpaceDetailResponse,
  );
}

export function getSpaceFreshnessDiagnostic(
  spaceId: string,
): Promise<SpaceFreshnessDiagnosticResponse> {
  return invoke<unknown>("get_space_freshness_diagnostic", { spaceId }).then(
    parseSpaceFreshnessDiagnosticResponse,
  );
}

export function retrySpaceFreshness(
  spaceId: string,
): Promise<RetrySpaceFreshnessResponse> {
  return invoke<unknown>("retry_space_freshness", { spaceId }).then(
    parseRetrySpaceFreshnessResponse,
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

export function getSpaceApprovalJoinRequests(
  spaceId: string,
  cursor: string | null,
  limit: number,
): Promise<SpaceApprovalJoinRequestsPageResponse> {
  assertAuthorityId(spaceId, "spaceId");
  if (
    (cursor !== null && !SPACE_APPROVAL_JOIN_REQUEST_CURSOR.test(cursor)) ||
    !Number.isSafeInteger(limit) ||
    limit < 1 ||
    limit > SPACE_APPROVAL_JOIN_REQUEST_PAGE_LIMIT
  ) {
    throw new Error("Space approval join request query is invalid");
  }
  return invoke<unknown>("get_space_approval_join_requests", {
    spaceId,
    cursor,
    limit,
  }).then((value) => parseSpaceApprovalJoinRequestsPageResponse(value, spaceId));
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
  const request = governanceMutationSnapshot(
    spaceId,
    targetAccountId,
    expectedRoomRevision,
    "invite",
  );
  return invoke<unknown>("invite_space_member", {
    spaceId: request.spaceId,
    targetAccountId: request.targetAccountId,
    expectedRoomRevision: request.expectedRoomRevision,
  }).then((value) => parseSpaceGovernanceMutationResponse(value, request));
}

export function revokeSpaceInvite(
  spaceId: string,
  targetAccountId: string,
  expectedRoomRevision: string,
): Promise<SpaceGovernanceMutationResponse> {
  const request = governanceMutationSnapshot(
    spaceId,
    targetAccountId,
    expectedRoomRevision,
    "revoke_invite",
  );
  return invoke<unknown>("revoke_space_invite", {
    spaceId: request.spaceId,
    targetAccountId: request.targetAccountId,
    expectedRoomRevision: request.expectedRoomRevision,
  }).then((value) => parseSpaceGovernanceMutationResponse(value, request));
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
  const request = spaceJoinApprovalSnapshot(
    spaceId,
    requesterAccountId,
    requestNonce,
    expectedRoomRevision,
  );
  return invoke<unknown>("approve_space_join_request", {
    spaceId: request.spaceId,
    requesterAccountId: request.requesterAccountId,
    requestNonce: request.requestNonce,
    expectedRoomRevision: request.expectedRoomRevision,
  }).then((value) => parseApproveSpaceJoinRequestResponse(value, request));
}

export function acceptSpaceApprovalJoinRequest(
  spaceId: string,
  requestDigest: string,
  expectedRoomRevision: string,
): Promise<SpaceApprovalJoinRequestMutationResponse> {
  const request = approvalJoinRequestSnapshot(
    spaceId,
    requestDigest,
    expectedRoomRevision,
    "accept",
  );
  return invoke<unknown>("accept_space_approval_join_request", {
    spaceId: request.spaceId,
    requestDigest: request.requestDigest,
    expectedRoomRevision: request.expectedRoomRevision,
  }).then((value) => parseSpaceApprovalJoinRequestMutationResponse(value, request));
}

export function denySpaceApprovalJoinRequest(
  spaceId: string,
  requestDigest: string,
  expectedRoomRevision: string,
): Promise<SpaceApprovalJoinRequestMutationResponse> {
  const request = approvalJoinRequestSnapshot(
    spaceId,
    requestDigest,
    expectedRoomRevision,
    "deny",
  );
  return invoke<unknown>("deny_space_approval_join_request", {
    spaceId: request.spaceId,
    requestDigest: request.requestDigest,
    expectedRoomRevision: request.expectedRoomRevision,
  }).then((value) => parseSpaceApprovalJoinRequestMutationResponse(value, request));
}

export function changeSpaceGovernance(
  spaceId: string,
  expectedRoomRevision: string,
  change: SpaceGovernanceChange,
): Promise<SpaceGovernanceMutationResponse> {
  const request = governanceChangeSnapshot(spaceId, expectedRoomRevision, change);
  return invoke<unknown>("change_space_governance", {
    spaceId: request.spaceId,
    expectedRoomRevision: request.expectedRoomRevision,
    change: request.change,
  }).then((value) => parseSpaceGovernanceMutationResponse(value, request.response));
}

export function sendSpaceMessage(
  spaceId: string,
  channelId: string,
  payload: SpaceMessageCreatePayload,
): Promise<SendSpaceMessageResponse> {
  const attachmentSelection =
    payload.attachmentSelection === null
      ? null
      : parseSpaceAttachmentSelectionRef(payload.attachmentSelection);
  return invoke<SendSpaceMessageResponse>("send_space_message", {
    spaceId,
    channelId,
    expectedRoomRevision: payload.expectedRoomRevision,
    text: payload.text,
    mentionedAccountIds: payload.mentionedAccountIds,
    attachmentSelection,
  });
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

export function commandErrorDiagnostic(error: unknown): string | null {
  if (typeof error !== "object" || error === null || !("diagnostic" in error)) return null;
  const diagnostic = (error as BackendCommandError).diagnostic;
  if (typeof diagnostic === "string" && /^[a-z0-9_]{1,128}$/u.test(diagnostic)) {
    return diagnostic;
  }
  return null;
}
