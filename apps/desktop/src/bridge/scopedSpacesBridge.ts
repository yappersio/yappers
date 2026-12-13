import { suppressInboxChange } from "../state/inboxLocalChanges";
import { BridgeValidationError } from "./commandErrors";
// Scoped-protocol bridge: spaces, channels/categories and members (ADR 0055
// plan slice S7b2a). Mirrors the five `scoped_*` Tauri commands registered
// from `src-tauri/src/scoped_commands.rs` whose own state methods live in
// `src-tauri/src/state/scoped_spaces.rs` (S7b1a): `scoped_list_spaces`,
// `scoped_create_space`, `scoped_space_channels`, `scoped_create_channel`,
// `scoped_space_members_page` (P-PRESENCE-SCALE: also the member cards, the member
// photo and what is on screen). Message and invite commands from that same Rust
// file are their own sibling bridge modules
// (`scopedMessagesBridge.ts`/`scopedInvitesBridge.ts`), matching this file's
// own narrower scope.
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.
//
// ADR 0055 plan slice S36b: a Space summary also states the local account's
// own permissions (by name, never a raw mask) and whether it is an Admin,
// and a member row whether the member is an Admin and which roles it holds.
//
// ADR 0055 plan slice S36c: only a channel the local account reads is
// listed, with how it may use it (`mode`) and whether it is private, and a
// new channel is created with an access choice -- open, private to chosen
// members and roles, or an announcement channel everyone reads and chosen
// members and roles write (see `state/scoped_channel_access.rs`'s own doc).
//
// Plan slice V9: a channel is text or voice (ADR 0055 owner decision 43),
// named at its creation for good and stated by every channel summary; a
// voice channel carries no messages.
//
// ADR 0055 plan slices S41d and S42d: a Space summary states whether its
// owner deleted it (the owner's own deleted Space is never listed), and a
// channel summary its topic and how many of its messages show as pinned; a
// deleted channel is never listed.
//
// ADR 0055 plan slice S37f: the Space list also names every Space the
// account's directory lists that this device is still fetching from the
// account's other devices or a member. 0.0.1 test #75: it carries the name
// the account's backup gave it, how long it has waited and how many members
// can serve it; `scopedRetrySyncingSpace` tries it again now and
// `scopedRemoveSyncingSpace` leaves it. 0.0.1 test #185: that leave is done at
// once (`"left"`) or waits until a member or another device of the account is
// reached (`"pending"`); either way the Space is no longer listed.
//
// Plan slice T15: a new Space also gets a `general-chat` text channel and a
// `general-voice` voice channel, made by the same command; when one of them
// could not be made the Space stays and the response says why.
//
// Test round 1, T10: a channel may carry an icon, an icon id of the app's
// built-in set shown before its name, chosen at its creation and set or
// cleared by `scopedUpdateChannel` (`scoped_update_channel`, whose state
// method lives in `src-tauri/src/state/scoped_space_settings.rs`). A member
// row lists its roles in the Space's role order, its top role first (see
// `scopedRolesBridge.ts`'s `scopedMemberRoleLook`).
//
// Test round 1, T29a and T29b: a Space is renamed and deleted, and a channel
// deleted, through `scopedRenameSpace`, `scopedDeleteSpace` and
// `scopedDeleteChannel` (the commands beside `scoped_update_channel`, same
// state file).

import { invoke } from "@tauri-apps/api/core";

import { profileAvatarMediaType, type ProfileAvatarImage } from "./backend";
import { parseScopedCoverSummary, type ScopedCoverSummary } from "./scopedCoverBridge";

import {
  array,
  assertBoolean,
  assertNonEmptyString,
  assertOptionalScopedIconId,
  assertOptionalScopedId,
  assertOptionalString,
  assertClosedValue,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  isScopedIconId,
  parseScopedOperationResponse,
  parseScopedPermissionList,
  record,
  SCOPED_CHANNEL_MODES,
  scopedChannelGranteeArgument,
  U16_MAX,
  U32_MAX,
  type ScopedChannelGrantee,
  type ScopedChannelMode,
  type ScopedOperationResponse,
  type ScopedPermission,
} from "./scopedValidation";

export interface ScopedSpaceAvatarSummary {
  operationId: string;
  mediaType: string;
  pixelWidth: number;
  pixelHeight: number;
  encodedBytes: number;
  available: boolean;
}

export interface ScopedSpaceSummary {
  spaceId: string;
  name: string;
  ownerAccountId: string | null;
  isOwner: boolean;
  isMember: boolean;
  /** The local account's own permissions in this Space, ascending: every one for the owner and for an Admin, the Space's default ones united with its roles' for anyone else. */
  permissions: ScopedPermission[];
  /** Whether the local account is a system Admin of this Space; the owner is a class of its own, never an Admin. */
  isAdmin: boolean;
  channelCount: number;
  avatar: ScopedSpaceAvatarSummary | null;
  /** The banner across the top of the Space's channel list; absent for none. */
  banner?: ScopedCoverSummary;
  /** Whether its owner deleted the Space: the members see it as deleted and remove it by leaving. */
  archived: boolean;
  /** The Space holds governance this build cannot apply: key rotations and access grants wait for an update. */
  keysNeedUpdate: boolean;
}

/**
 * How this device is getting on with a Space it is still fetching: `connecting` while a device
 * or member is being reached, `noPeerReachable` while none is, `unreachable` once none was for a
 * day since this device first listed it.
 */
export type ScopedSyncingState = "connecting" | "noPeerReachable" | "unreachable";

export const SCOPED_SYNCING_STATES: readonly ScopedSyncingState[] = [
  "connecting",
  "noPeerReachable",
  "unreachable",
];

/** A Space the account belongs to that this device holds nothing of yet. */
export interface ScopedSyncingSpace {
  spaceId: string;
  /** The name the account's backup gave it; `null` without one. */
  name: string | null;
  /** When the account's directory recorded the membership, in Unix milliseconds. */
  sinceMs: number;
  state: ScopedSyncingState;
  /** When this device last tried to reach a member there; `null` while it never did. */
  lastAttemptMs: number | null;
  /** How many other members the account's directory names to fetch it from. */
  knownMembers: number;
}

export interface ScopedSpaceListResponse {
  spaces: ScopedSpaceSummary[];
  syncing: ScopedSyncingSpace[];
  /** Live Spaces past the account's 1,024-entry directory bound that the list cannot show. */
  directoryOverflow?: number;
}

export interface ScopedCreateSpaceResponse {
  spaceId: string;
  genesisOperationId: string;
  /** The stable code of the failure that left the Space without its first channels; `null` when both were made. The Space exists either way. */
  defaultChannelsErrorCode: string | null;
}

export interface ScopedChannelSummary {
  channelId: string;
  name: string;
  /** How the local account may use the channel: `read_only` refuses its sends. */
  mode: ScopedChannelMode;
  channelType: ScopedChannelType;
  /** Whether no live grant to everyone stands in the channel, so only its access list, the owner and the Admins read it. */
  isPrivate: boolean;
  unreadCount: number;
  categoryId: string | null;
  /** The channel's topic, `null` while none is set; a line feed is its only line break. */
  topic: string | null;
  /** The icon id shown before the channel's name (`isScopedIconId`); `null` for none. */
  icon: string | null;
  /** #214: the text channel a voice channel names as its chat, absent for none. */
  chatChannelId?: string;
  /** The cover image behind the channel's header; absent for none. */
  cover?: ScopedCoverSummary;
  /** How many of the channel's messages show as pinned on this device. */
  pinnedCount: number;
  /**
   * SEC-1: the local account lacks `manage_channels` and this channel has been exposed to a
   * removed member for more than ten minutes, so the UI says they may still read new messages.
   * Sends are not held.
   */
  removedMemberMayRead: boolean;
}

/** What a channel carries: messages, or live voice. */
// Plan slice S1: an app room is a real channel the core admits. This build
// lists it and shows the "needs a newer Yappers" card; it creates none.
export const SCOPED_CHANNEL_TYPES = ["text", "voice", "app", "forum"] as const;
export type ScopedChannelType = (typeof SCOPED_CHANNEL_TYPES)[number];

export interface ScopedCategorySummary {
  categoryId: string;
  name: string;
}

export interface ScopedSpaceChannelsResponse {
  channels: ScopedChannelSummary[];
  categories: ScopedCategorySummary[];
}

export interface ScopedCreateChannelResponse {
  channelId: string;
}

/**
 * Who may read and write a new channel beside its creator, who always reads
 * and writes it: every member (`open`); only the chosen members and roles
 * (`private`); or every member reading and only the chosen members and roles
 * writing (`announcement`). `grantees` and `writers` never name everyone.
 */
export type ScopedChannelAccessChoice =
  | { kind: "open" }
  | { kind: "private"; grantees: readonly ScopedChannelGrantee[] }
  | { kind: "announcement"; writers: readonly ScopedChannelGrantee[] };

export interface ScopedSpaceMember {
  accountId: string;
  isOwner: boolean;
  isLocal: boolean;
  /**
   * The member's display name: the name it signed for this Space, or the local account's own
   * profile name; `null` until this device holds one. A friend's contact name takes precedence.
   */
  displayName: string | null;
  membershipOperationId: string;
  /** Whether the member is a system Admin: every assignable permission. Never the owner. */
  isAdmin: boolean;
  /** Every role the member holds, by role id, in the Space's role order: its top role first (see `scopedRolesBridge.ts`). */
  roleIds: string[];
  /**
   * Whether the card this device holds of the member (the local account's own profile, for the
   * local account) carries a profile photo. Test round 1, T9: the photo itself is one
   * `readProfileAvatar` read, keyed by `profileRevision` (`state/photos/personPhotos.ts`).
   */
  hasAvatar: boolean;
  /** The profile revision of that card, which moves with every profile change; `null` while this device holds no card of the member. */
  profileRevision: number | null;
  /** R4-C-02: the photo's hash (hex), what its read is keyed by; `null` without a photo. */
  photoHash: string | null;
  /** The member's account declares itself automated (a bot): a BOT badge by its name. */
  automated: boolean;
  /** An AI model operates the bot (docs/design/bot-mcp.md 5.8): an AI badge by the BOT badge. */
  aiOperated?: boolean;
}

function parseScopedSpaceAvatarSummary(value: unknown): ScopedSpaceAvatarSummary {
  const avatar = record(value, "Scoped space avatar summary");
  exactKeys(
    avatar,
    ["operationId", "mediaType", "pixelWidth", "pixelHeight", "encodedBytes", "available"],
    "Scoped space avatar summary",
  );
  assertScopedId(avatar.operationId, "operationId");
  assertNonEmptyString(avatar.mediaType, "Scoped space avatar summary mediaType");
  assertSafeCount(avatar.pixelWidth, "Scoped space avatar summary pixelWidth", U16_MAX);
  assertSafeCount(avatar.pixelHeight, "Scoped space avatar summary pixelHeight", U16_MAX);
  assertSafeCount(avatar.encodedBytes, "Scoped space avatar summary encodedBytes", U32_MAX);
  assertBoolean(avatar.available, "Scoped space avatar summary available");
  return {
    operationId: avatar.operationId,
    mediaType: avatar.mediaType,
    pixelWidth: avatar.pixelWidth,
    pixelHeight: avatar.pixelHeight,
    encodedBytes: avatar.encodedBytes,
    available: avatar.available,
  };
}

function parseScopedSpaceSummary(value: unknown): ScopedSpaceSummary {
  const summary = record(value, "Scoped space summary");
  const hasBanner = Object.hasOwn(summary, "banner");
  exactKeys(
    summary,
    [
      ...(hasBanner ? ["banner"] : []),
      "spaceId",
      "name",
      "ownerAccountId",
      "isOwner",
      "isMember",
      "permissions",
      "isAdmin",
      "channelCount",
      "avatar",
      "archived",
      "keysNeedUpdate",
    ],
    "Scoped space summary",
  );
  assertScopedId(summary.spaceId, "spaceId");
  assertNonEmptyString(summary.name, "Scoped space summary name");
  assertOptionalScopedId(summary.ownerAccountId, "ownerAccountId");
  assertBoolean(summary.isOwner, "Scoped space summary isOwner");
  assertBoolean(summary.isMember, "Scoped space summary isMember");
  const permissions = parseScopedPermissionList(
    summary.permissions,
    "Scoped space summary permissions",
  );
  assertBoolean(summary.isAdmin, "Scoped space summary isAdmin");
  assertSafeCount(summary.channelCount, "Scoped space summary channelCount", U32_MAX);
  const avatar = summary.avatar === null ? null : parseScopedSpaceAvatarSummary(summary.avatar);
  const banner = hasBanner ? parseScopedCoverSummary(summary.banner, "space banner") : null;
  assertBoolean(summary.archived, "Scoped space summary archived");
  assertBoolean(summary.keysNeedUpdate, "Scoped space summary keysNeedUpdate");
  return {
    spaceId: summary.spaceId,
    name: summary.name,
    ownerAccountId: summary.ownerAccountId,
    isOwner: summary.isOwner,
    isMember: summary.isMember,
    permissions,
    isAdmin: summary.isAdmin,
    channelCount: summary.channelCount,
    avatar,
    ...(banner === null ? {} : { banner }),
    archived: summary.archived,
    keysNeedUpdate: summary.keysNeedUpdate,
  };
}

function parseScopedSyncingSpace(value: unknown): ScopedSyncingSpace {
  const space = record(value, "Scoped syncing space");
  exactKeys(space, ["spaceId", "name", "sinceMs", "state", "lastAttemptMs", "knownMembers"],
    "Scoped syncing space");
  assertScopedId(space.spaceId, "Scoped syncing space spaceId");
  if (space.name !== null) assertNonEmptyString(space.name, "Scoped syncing space name");
  assertSafeCount(space.sinceMs, "Scoped syncing space sinceMs");
  assertClosedValue(space.state, SCOPED_SYNCING_STATES, "Scoped syncing space state");
  if (space.lastAttemptMs !== null) {
    assertSafeCount(space.lastAttemptMs, "Scoped syncing space lastAttemptMs");
  }
  assertSafeCount(space.knownMembers, "Scoped syncing space knownMembers");
  return {
    spaceId: space.spaceId,
    name: space.name,
    sinceMs: space.sinceMs,
    state: space.state,
    lastAttemptMs: space.lastAttemptMs,
    knownMembers: space.knownMembers,
  };
}

function parseScopedSpaceListResponse(value: unknown): ScopedSpaceListResponse {
  const response = record(value, "Scoped space list response");
  exactKeys(response, ["spaces", "syncing", "directoryOverflow"], "Scoped space list response");
  const spaces = array(response.spaces, "Scoped space list spaces").map(parseScopedSpaceSummary);
  const syncing = array(response.syncing, "Scoped space list syncing").map(parseScopedSyncingSpace);
  assertSafeCount(response.directoryOverflow, "Scoped space list directoryOverflow");
  return { spaces, syncing, directoryOverflow: response.directoryOverflow };
}

/** The `{code}` a failed channel command would have answered with, or `null` while none failed. */
function parseDefaultChannelsErrorCode(value: unknown): string | null {
  if (value === null) return null;
  const error = record(value, "Scoped create space defaultChannelsError");
  exactKeys(error, ["code"], "Scoped create space defaultChannelsError");
  assertNonEmptyString(error.code, "defaultChannelsError code");
  return error.code;
}

function parseScopedCreateSpaceResponse(value: unknown): ScopedCreateSpaceResponse {
  const response = record(value, "Scoped create space response");
  exactKeys(
    response,
    ["spaceId", "genesisOperationId", "defaultChannelsError"],
    "Scoped create space response",
  );
  assertScopedId(response.spaceId, "spaceId");
  assertScopedId(response.genesisOperationId, "genesisOperationId");
  return {
    spaceId: response.spaceId,
    genesisOperationId: response.genesisOperationId,
    defaultChannelsErrorCode: parseDefaultChannelsErrorCode(response.defaultChannelsError),
  };
}

function parseScopedChannelSummary(value: unknown): ScopedChannelSummary {
  const channel = record(value, "Scoped channel summary");
  // #214: the host names a voice channel's chat only when it has one.
  const hasChat = Object.hasOwn(channel, "chatChannelId");
  const hasCover = Object.hasOwn(channel, "cover");
  exactKeys(
    channel,
    [
      ...(hasChat ? ["chatChannelId"] : []),
      ...(hasCover ? ["cover"] : []),
      "channelId",
      "name",
      "mode",
      "channelType",
      "isPrivate",
      "unreadCount",
      "categoryId",
      "topic",
      "icon",
      "pinnedCount",
      "removedMemberMayRead",
    ],
    "Scoped channel summary",
  );
  assertScopedId(channel.channelId, "channelId");
  assertNonEmptyString(channel.name, "Scoped channel summary name");
  assertClosedValue(channel.mode, SCOPED_CHANNEL_MODES, "Scoped channel summary mode");
  assertClosedValue(
    channel.channelType,
    SCOPED_CHANNEL_TYPES,
    "Scoped channel summary channelType",
  );
  assertBoolean(channel.isPrivate, "Scoped channel summary isPrivate");
  assertSafeCount(channel.unreadCount, "Scoped channel summary unreadCount", U32_MAX);
  assertOptionalScopedId(channel.categoryId, "categoryId");
  // A set topic is never empty: an empty one clears it to `null`.
  if (channel.topic !== null) {
    assertNonEmptyString(channel.topic, "Scoped channel summary topic");
  }
  assertOptionalScopedIconId(channel.icon, "Scoped channel summary icon");
  assertSafeCount(channel.pinnedCount, "Scoped channel summary pinnedCount", U32_MAX);
  if (hasChat) assertScopedId(channel.chatChannelId, "chatChannelId");
  const cover = hasCover ? parseScopedCoverSummary(channel.cover, "channel cover") : null;
  assertBoolean(
    channel.removedMemberMayRead,
    "Scoped channel summary removedMemberMayRead",
  );
  return {
    channelId: channel.channelId,
    name: channel.name,
    mode: channel.mode,
    channelType: channel.channelType,
    isPrivate: channel.isPrivate,
    unreadCount: channel.unreadCount,
    categoryId: channel.categoryId,
    topic: channel.topic as string | null,
    icon: channel.icon,
    pinnedCount: channel.pinnedCount,
    ...(hasChat ? { chatChannelId: channel.chatChannelId as string } : {}),
    ...(cover === null ? {} : { cover }),
    removedMemberMayRead: channel.removedMemberMayRead,
  };
}

function parseScopedCategorySummary(value: unknown): ScopedCategorySummary {
  const category = record(value, "Scoped category summary");
  exactKeys(category, ["categoryId", "name"], "Scoped category summary");
  assertScopedId(category.categoryId, "categoryId");
  assertNonEmptyString(category.name, "Scoped category summary name");
  return { categoryId: category.categoryId, name: category.name };
}

function parseScopedSpaceChannelsResponse(value: unknown): ScopedSpaceChannelsResponse {
  const response = record(value, "Scoped space channels response");
  exactKeys(response, ["channels", "categories"], "Scoped space channels response");
  const channels = array(response.channels, "Scoped space channels channels").map(
    parseScopedChannelSummary,
  );
  const categories = array(response.categories, "Scoped space channels categories").map(
    parseScopedCategorySummary,
  );
  return { channels, categories };
}

function parseScopedCreateChannelResponse(value: unknown): ScopedCreateChannelResponse {
  const response = record(value, "Scoped create channel response");
  exactKeys(response, ["channelId"], "Scoped create channel response");
  assertScopedId(response.channelId, "channelId");
  return { channelId: response.channelId };
}

function parseScopedSpaceMember(value: unknown): ScopedSpaceMember {
  const member = record(value, "Scoped space member");
  exactKeys(
    member,
    [
      "accountId",
      "isOwner",
      "isLocal",
      "displayName",
      "membershipOperationId",
      "isAdmin",
      "roleIds",
      "hasAvatar",
      "profileRevision",
      "photoHash",
      "automated",
      ...(Object.hasOwn(member, "aiOperated") ? ["aiOperated"] : []),
    ],
    "Scoped space member",
  );
  assertScopedId(member.accountId, "accountId");
  assertBoolean(member.isOwner, "Scoped space member isOwner");
  assertBoolean(member.isLocal, "Scoped space member isLocal");
  assertOptionalString(member.displayName, "Scoped space member displayName");
  assertScopedId(member.membershipOperationId, "membershipOperationId");
  assertBoolean(member.isAdmin, "Scoped space member isAdmin");
  const roleIds = array(member.roleIds, "Scoped space member roleIds").map((roleId) => {
    assertScopedId(roleId, "roleId");
    return roleId;
  });
  assertBoolean(member.hasAvatar, "Scoped space member hasAvatar");
  // A profile revision counts up from 1; a member with no photo may still have a card.
  if (member.profileRevision !== null) {
    assertSafeCount(member.profileRevision, "Scoped space member profileRevision");
  }
  if (member.photoHash !== null) assertScopedId(member.photoHash, "Scoped space member photoHash");
  assertBoolean(member.automated, "Scoped space member automated");
  if (member.aiOperated !== undefined) assertBoolean(member.aiOperated, "Scoped space member aiOperated");
  return {
    accountId: member.accountId,
    isOwner: member.isOwner,
    isLocal: member.isLocal,
    displayName: member.displayName,
    membershipOperationId: member.membershipOperationId,
    isAdmin: member.isAdmin,
    roleIds,
    hasAvatar: member.hasAvatar,
    profileRevision: member.profileRevision as number | null,
    photoHash: member.photoHash as string | null,
    automated: member.automated,
    ...(member.aiOperated === true ? { aiOperated: true } : {}),
  };
}

/** P-PRESENCE-SCALE section 3: one page of a Space's members, in ascending account order. */
export interface ScopedSpaceMembersPage {
  members: ScopedSpaceMember[];
  /** The cursor of the page after this one; `null` on the last. */
  next: string | null;
  /** How many members the Space has. */
  total: number;
  /** How many of them declare themselves automated (bots). */
  bots: number;
}

/** The most members one `scopedSpaceMembersPage` returns (`MAX_MEMBER_PAGE` in `scoped_presence_scale.rs`). */
export const SCOPED_MEMBER_PAGE_MAX = 500;

/** The most accounts one `scopedRequestMemberCards` asks for (`ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED`). */
export const SCOPED_MEMBER_CARDS_PER_REQUEST = 64;

export function parseScopedSpaceMembersPage(value: unknown): ScopedSpaceMembersPage {
  const page = record(value, "Scoped space members page");
  exactKeys(page, ["members", "next", "total", "bots"], "Scoped space members page");
  const members = array(page.members, "Scoped space members page members").map(
    parseScopedSpaceMember,
  );
  assertOptionalScopedId(page.next, "next");
  assertSafeCount(page.total, "Scoped space members page total");
  assertSafeCount(page.bots, "Scoped space members page bots");
  return { members, next: page.next, total: page.total, bots: page.bots };
}

/** At most `limit` members of `spaceId` after the cursor `after` (`null` for the first page). */
export async function scopedSpaceMembersPage(
  spaceId: string,
  after: string | null,
  limit: number,
): Promise<ScopedSpaceMembersPage> {
  assertScopedId(spaceId, "spaceId");
  if (after !== null) assertScopedId(after, "after");
  assertSafeCount(limit, "limit", SCOPED_MEMBER_PAGE_MAX);
  return invoke<unknown>("scoped_space_members_page", {
    spaceId,
    ...(after === null ? {} : { after }),
    limit,
  }).then(parseScopedSpaceMembersPage);
}

/**
 * G7-01: the rows of `accountIds` in `spaceId`, at most `SCOPED_MEMBER_PAGE_MAX`, for the rows a
 * `spaceMemberProfiles` invalidation names; an account that is no current member is left out.
 */
export async function scopedSpaceMembersById(
  spaceId: string,
  accountIds: readonly string[],
): Promise<ScopedSpaceMember[]> {
  assertScopedId(spaceId, "spaceId");
  if (accountIds.length > SCOPED_MEMBER_PAGE_MAX)
    throw new BridgeValidationError("accountIds is invalid");
  for (const accountId of accountIds) assertScopedId(accountId, "accountId");
  const value = await invoke<unknown>("scoped_space_members_by_id", {
    spaceId,
    accountIds: [...accountIds],
  });
  const response = record(value, "Scoped space members by id");
  exactKeys(response, ["members"], "Scoped space members by id");
  return array(response.members, "Scoped space members by id members").map(parseScopedSpaceMember);
}

/**
 * Which of the reader's Spaces list each of `accountIds` (at most `SCOPED_MEMBER_PAGE_MAX`), as
 * Space ids in the order asked: one read that never waits for the backend's operations lock.
 */
export async function scopedSharedSpaces(
  accountIds: readonly string[],
): Promise<ReadonlyMap<string, readonly string[]>> {
  if (accountIds.length > SCOPED_MEMBER_PAGE_MAX)
    throw new BridgeValidationError("accountIds is invalid");
  for (const accountId of accountIds) assertScopedId(accountId, "accountId");
  return parseScopedSharedSpaces(
    await invoke<unknown>("scoped_shared_spaces", { accountIds: [...accountIds] }),
    accountIds,
  );
}

/** `scoped_shared_spaces`' answer, one entry per asked account in the order asked. */
export function parseScopedSharedSpaces(
  value: unknown,
  asked: readonly string[],
): ReadonlyMap<string, readonly string[]> {
  const response = record(value, "Scoped shared spaces");
  exactKeys(response, ["accounts"], "Scoped shared spaces");
  const entries = array(response.accounts, "Scoped shared spaces accounts");
  if (entries.length !== asked.length)
    throw new BridgeValidationError("Scoped shared spaces accounts is invalid");
  const shared = new Map<string, readonly string[]>();
  entries.forEach((value, index) => {
    const entry = record(value, "Scoped shared spaces account");
    exactKeys(entry, ["accountId", "spaceIds"], "Scoped shared spaces account");
    if (entry.accountId !== asked[index]) throw new BridgeValidationError("accountId is invalid");
    const spaceIds = array(entry.spaceIds, "Scoped shared spaces spaceIds");
    for (const spaceId of spaceIds) assertScopedId(spaceId, "spaceId");
    shared.set(entry.accountId, spaceIds as string[]);
  });
  return shared;
}

/** #52: one page of the members whose name matches a search, and the cursor of the next page. */
export interface ScopedSpaceMemberSearch {
  members: ScopedSpaceMember[];
  next: string | null;
}

/** The most members one `scopedSearchSpaceMembers` returns. */
export const SCOPED_MEMBER_SEARCH_MAX = 50;

export function parseScopedSpaceMemberSearch(value: unknown): ScopedSpaceMemberSearch {
  const page = record(value, "Scoped space member search");
  exactKeys(page, ["members", "next"], "Scoped space member search");
  const members = array(page.members, "Scoped space member search members").map(
    parseScopedSpaceMember,
  );
  if (
    page.next !== null &&
    (typeof page.next !== "string" || !/^[0-9a-f]{2,512}$/u.test(page.next))
  ) {
    throw new BridgeValidationError("next is invalid");
  }
  return { members, next: page.next as string | null };
}

/**
 * #52: members of `spaceId` whose name matches `query`, at most `limit` after the cursor `after`. An
 * empty query matches no one: a picker offers Everyone and the roles then.
 */
export async function scopedSearchSpaceMembers(
  spaceId: string,
  query: string,
  after: string | null,
  limit: number,
): Promise<ScopedSpaceMemberSearch> {
  assertScopedId(spaceId, "spaceId");
  assertSafeCount(limit, "limit", SCOPED_MEMBER_SEARCH_MAX);
  if (query.length > 256) throw new BridgeValidationError("query is invalid");
  return invoke<unknown>("scoped_search_space_members", {
    spaceId,
    query,
    after,
    limit,
  }).then(parseScopedSpaceMemberSearch);
}

/** Asks the Space's sessions for the newer cards of the member rows on screen, at most 64 at once. */
export async function scopedRequestMemberCards(
  spaceId: string,
  accountIds: readonly string[],
): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  if (accountIds.length === 0 || accountIds.length > SCOPED_MEMBER_CARDS_PER_REQUEST) {
    throw new BridgeValidationError("accountIds is invalid");
  }
  for (const accountId of accountIds) assertScopedId(accountId, "accountId");
  await invoke<unknown>("scoped_request_member_cards", { spaceId, accountIds: [...accountIds] });
}

/**
 * The photo `accountId` shows in `spaceId`, fetched first when this device lacks it; `null` when it
 * shows none. The bytes come raw (an `ArrayBuffer`), as `readProfileAvatar`'s do.
 */
export async function scopedMemberPhoto(
  spaceId: string,
  accountId: string,
): Promise<ProfileAvatarImage | null> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  const value = await invoke<unknown>("scoped_member_photo", { spaceId, accountId });
  if (!(value instanceof ArrayBuffer))
    throw new BridgeValidationError("Scoped member photo response is invalid");
  if (value.byteLength === 0) return null;
  const mediaType = profileAvatarMediaType(new Uint8Array(value));
  if (mediaType === null)
    throw new BridgeValidationError("Scoped member photo response is invalid");
  return { bytes: value, mediaType };
}

/** What the window shows: the Space `spaceId` with `channelId` open, or nothing (`spaceId` null). */
export async function scopedSetOnScreen(
  spaceId: string | null,
  channelId: string | null,
): Promise<void> {
  if (spaceId === null && channelId !== null)
    throw new BridgeValidationError("channelId is invalid");
  if (spaceId !== null) assertScopedId(spaceId, "spaceId");
  if (channelId !== null) assertScopedId(channelId, "channelId");
  await invoke<unknown>("scoped_set_on_screen", {
    ...(spaceId === null ? {} : { spaceId }),
    ...(channelId === null ? {} : { channelId }),
  });
}

export async function scopedListSpaces(): Promise<ScopedSpaceListResponse> {
  return invoke<unknown>("scoped_list_spaces").then(parseScopedSpaceListResponse);
}

/** Tries `spaceId`, a Space this device is still fetching, again now (0.0.1 test #75). */
export async function scopedRetrySyncingSpace(spaceId: string): Promise<void> {
  assertScopedId(spaceId, "spaceId");
  await invoke<unknown>("scoped_retry_syncing_space", { spaceId });
}

/** How leaving a Space this device is still fetching went (#185). */
export type ScopedSyncingSpaceLeaveOutcome = "left" | "pending";

const SYNCING_SPACE_LEAVE_OUTCOMES: readonly ScopedSyncingSpaceLeaveOutcome[] = ["left", "pending"];

function parseScopedSyncingSpaceLeave(value: unknown): ScopedSyncingSpaceLeaveOutcome {
  const response = record(value, "Scoped syncing Space leave response");
  exactKeys(response, ["outcome"], "Scoped syncing Space leave response");
  assertClosedValue(response.outcome, SYNCING_SPACE_LEAVE_OUTCOMES, "outcome");
  return response.outcome;
}

/**
 * Leaves `spaceId`, a Space this device is still fetching (#75, #185): `"left"` at once, or
 * `"pending"` until a member or another device of the account is reached.
 */
export async function scopedRemoveSyncingSpace(
  spaceId: string,
): Promise<ScopedSyncingSpaceLeaveOutcome> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_remove_syncing_space", { spaceId }).then(
    parseScopedSyncingSpaceLeave,
  );
}

export async function scopedCreateSpace(name: string, joinPolicy: import("./scopedJoinBridge").ScopedJoinPolicy): Promise<ScopedCreateSpaceResponse> {
  return invoke<unknown>("scoped_create_space", { name, joinPolicy }).then(parseScopedCreateSpaceResponse);
}

export async function scopedSpaceChannels(spaceId: string): Promise<ScopedSpaceChannelsResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_space_channels", { spaceId }).then(
    parseScopedSpaceChannelsResponse,
  );
}

/** A grantee list a private or announcement choice sends: every grantee a member or a role. */
function scopedChosenGrantees(
  grantees: readonly ScopedChannelGrantee[],
  field: string,
): ScopedChannelGrantee[] {
  return grantees.map((grantee) => {
    const argument = scopedChannelGranteeArgument(grantee, field);
    if (argument.kind === "everyone") throw new BridgeValidationError(`${field} is invalid`);
    return argument;
  });
}

function scopedChannelAccessArgument(access: ScopedChannelAccessChoice): Record<string, unknown> {
  switch (access.kind) {
    case "open":
      return { kind: "open" };
    case "private":
      return { kind: "private", grantees: scopedChosenGrantees(access.grantees, "grantees") };
    case "announcement":
      return { kind: "announcement", writers: scopedChosenGrantees(access.writers, "writers") };
    default:
      throw new BridgeValidationError("access is invalid");
  }
}

/** `icon`, an icon id of the app's built-in set shown before the channel's name, is optional. */
export async function scopedCreateChannel(
  spaceId: string,
  name: string,
  access: ScopedChannelAccessChoice,
  channelType: ScopedChannelType,
  icon: string | null = null,
): Promise<ScopedCreateChannelResponse> {
  assertScopedId(spaceId, "spaceId");
  assertClosedValue(channelType, SCOPED_CHANNEL_TYPES, "channelType");
  assertOptionalScopedIconId(icon, "icon");
  const accessArgument = scopedChannelAccessArgument(access);
  return invoke<unknown>("scoped_create_channel", {
    spaceId,
    name,
    access: accessArgument,
    channelType,
    icon,
  }).then(parseScopedCreateChannelResponse);
}

/**
 * A channel's settings to change: each left as it is when absent. An empty
 * `topic` clears the topic; `icon` is a new icon id, or `null` to clear it.
 */
export interface ScopedChannelUpdate {
  name?: string;
  topic?: string;
  icon?: string | null;
}

/** Renames the channel and/or sets its topic and/or its icon; needs `manage_channels`. At least one must be given. */
export async function scopedUpdateChannel(
  spaceId: string,
  channelId: string,
  update: ScopedChannelUpdate,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  const { name, topic, icon } = update;
  if (name === undefined && topic === undefined && icon === undefined) {
    throw new BridgeValidationError("update is invalid");
  }
  if (name !== undefined) assertNonEmptyString(name, "name");
  if (topic !== undefined && typeof topic !== "string")
    throw new BridgeValidationError("topic is invalid");
  if (icon !== undefined && icon !== null && !isScopedIconId(icon)) {
    throw new BridgeValidationError("icon is invalid");
  }
  // The backend reads an empty icon as "clear", as it reads an empty topic.
  return invoke<unknown>("scoped_update_channel", {
    spaceId,
    channelId,
    name,
    topic,
    icon: icon === null ? "" : icon,
  }).then(parseScopedOperationResponse);
}

/**
 * #214: sets the text channel a voice or app channel names as its own chat, or turns it off with
 * `null` (`scoped_set_channel_chat`). Needs `manage_channels`.
 */
export async function scopedSetChannelChat(
  spaceId: string,
  channelId: string,
  chatChannelId: string | null,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  if (chatChannelId !== null) assertScopedId(chatChannelId, "chatChannelId");
  return invoke<unknown>("scoped_set_channel_chat", { spaceId, channelId, chatChannelId }).then(
    parseScopedOperationResponse,
  );
}

/**
 * Deletes the channel for everyone as their devices receive it
 * (`scoped_delete_channel`): terminal, and it needs `manage_channels`.
 */
export async function scopedDeleteChannel(
  spaceId: string,
  channelId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_delete_channel", { spaceId, channelId }).then(
    parseScopedOperationResponse,
  );
}

/** Renames the Space (`scoped_rename_space`); needs `manage_space`. The name is trimmed by the backend. */
export async function scopedRenameSpace(
  spaceId: string,
  name: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertNonEmptyString(name, "name");
  return invoke<unknown>("scoped_rename_space", { spaceId, name }).then(
    parseScopedOperationResponse,
  );
}

/**
 * Deletes the Space for everyone as their devices receive it
 * (`scoped_delete_space`): owner only and terminal. Its members then see it as
 * `archived` in the Space list; the owner's own copy is not listed any more.
 */
export async function scopedDeleteSpace(spaceId: string): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  suppressInboxChange(`spaceRemoved:${spaceId}`);
  return invoke<unknown>("scoped_delete_space", { spaceId }).then(parseScopedOperationResponse);
}
