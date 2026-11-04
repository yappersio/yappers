import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";

import { SCOPED_CHANNEL_TYPES, type ScopedChannelType } from "./scopedSpacesBridge";
import { array, assertBoolean, assertClosedValue, assertNonEmptyString, assertOptionalScopedIconId,
  assertOptionalString, assertSafeCount, assertScopedId, exactKeys, record, SCOPED_CHANNEL_MODES,
  U32_MAX, type ScopedChannelMode } from "./scopedValidation";

export interface ScopedDashboardParticipant {
  accountId: string;
  displayName: string | null;
  blocked: boolean;
  muted: boolean;
  deafened: boolean;
}
export interface ScopedDashboardChannel {
  channelId: string;
  name: string;
  icon: string | null;
  isPrivate: boolean;
  mode: ScopedChannelMode;
  channelType: ScopedChannelType;
  unreadCount: number;
  /** Unread mentions this device can currently decrypt, including replies to the reader. */
  mentionCount: number;
  mentionsPartial: boolean;
  lastActivityMs: number | null;
  /** All current voice participants, unique by account. Text channels have none. */
  participants: ScopedDashboardParticipant[];
}
export interface ScopedSpaceDashboard {
  spaceId: string;
  memberCount: number;
  /** Unknown when this device does not share/receive Space presence. */
  onlineCount: number | null;
  unreadCount: number;
  mentionCount: number;
  mentionsPartial: boolean;
  lastActivityMs: number | null;
  /** Only live channels the reader can access. */
  channels: ScopedDashboardChannel[];
}

function optionalCount(value: unknown, label: string, max = Number.MAX_SAFE_INTEGER): number | null {
  if (value === null) return null;
  assertSafeCount(value, label, max);
  return value;
}
function participant(value: unknown): ScopedDashboardParticipant {
  const row = record(value, "Dashboard participant");
  exactKeys(row, ["accountId", "displayName", "blocked", "muted", "deafened"], "Dashboard participant");
  assertScopedId(row.accountId, "Dashboard participant accountId");
  assertOptionalString(row.displayName, "Dashboard participant displayName");
  assertBoolean(row.blocked, "Dashboard participant blocked");
  assertBoolean(row.muted, "Dashboard participant muted");
  assertBoolean(row.deafened, "Dashboard participant deafened");
  return { accountId: row.accountId, displayName: row.displayName,
    blocked: row.blocked, muted: row.muted, deafened: row.deafened };
}
function channel(value: unknown): ScopedDashboardChannel {
  const row = record(value, "Dashboard channel");
  exactKeys(row, ["channelId", "name", "icon", "isPrivate", "mode", "channelType", "unreadCount",
    "mentionCount", "mentionsPartial", "lastActivityMs", "participants"], "Dashboard channel");
  assertScopedId(row.channelId, "Dashboard channelId");
  assertNonEmptyString(row.name, "Dashboard channel name");
  assertOptionalScopedIconId(row.icon, "Dashboard channel icon");
  assertBoolean(row.isPrivate, "Dashboard channel isPrivate");
  assertClosedValue(row.mode, SCOPED_CHANNEL_MODES, "Dashboard channel mode");
  assertClosedValue(row.channelType, SCOPED_CHANNEL_TYPES, "Dashboard channelType");
  assertSafeCount(row.unreadCount, "Dashboard unreadCount", U32_MAX);
  assertSafeCount(row.mentionCount, "Dashboard mentionCount", row.unreadCount);
  assertBoolean(row.mentionsPartial, "Dashboard channel mentionsPartial");
  const participants = array(row.participants, "Dashboard participants").map(participant);
  if (new Set(participants.map((person) => person.accountId)).size !== participants.length ||
    (row.channelType === "text" && participants.length !== 0)) throw new BridgeValidationError("Dashboard participants are invalid");
  return { channelId: row.channelId, name: row.name, icon: row.icon, isPrivate: row.isPrivate,
    mode: row.mode, channelType: row.channelType, unreadCount: row.unreadCount, mentionCount: row.mentionCount,
    mentionsPartial: row.mentionsPartial,
    lastActivityMs: optionalCount(row.lastActivityMs, "Dashboard channel lastActivityMs"), participants };
}
function space(value: unknown): ScopedSpaceDashboard {
  const row = record(value, "Dashboard Space");
  exactKeys(row, ["spaceId", "memberCount", "onlineCount", "unreadCount", "mentionCount", "mentionsPartial", "lastActivityMs", "channels"], "Dashboard Space");
  assertScopedId(row.spaceId, "Dashboard spaceId");
  assertSafeCount(row.memberCount, "Dashboard memberCount", U32_MAX);
  assertSafeCount(row.unreadCount, "Dashboard unreadCount", U32_MAX);
  assertSafeCount(row.mentionCount, "Dashboard mentionCount", row.unreadCount);
  assertBoolean(row.mentionsPartial, "Dashboard Space mentionsPartial");
  const channels = array(row.channels, "Dashboard channels").map(channel);
  if (new Set(channels.map((item) => item.channelId)).size !== channels.length) throw new BridgeValidationError("Duplicate Dashboard channel");
  return { spaceId: row.spaceId, memberCount: row.memberCount,
    onlineCount: optionalCount(row.onlineCount, "Dashboard onlineCount", row.memberCount),
    unreadCount: row.unreadCount, mentionCount: row.mentionCount,
    mentionsPartial: row.mentionsPartial,
    lastActivityMs: optionalCount(row.lastActivityMs, "Dashboard lastActivityMs"), channels };
}

export function parseScopedSpacesDashboard(value: unknown, accountId: string): ScopedSpaceDashboard[] {
  assertScopedId(accountId, "Dashboard expected accountId");
  const response = record(value, "Spaces dashboard");
  exactKeys(response, ["accountId", "spaces"], "Spaces dashboard");
  assertScopedId(response.accountId, "Dashboard accountId");
  if (response.accountId !== accountId) throw new BridgeValidationError("Dashboard account changed");
  const spaces = array(response.spaces, "Dashboard spaces").map(space);
  if (new Set(spaces.map((item) => item.spaceId)).size !== spaces.length) throw new BridgeValidationError("Duplicate Dashboard Space");
  return spaces;
}

export async function scopedSpacesDashboard(accountId: string, spaceIds?: readonly string[]): Promise<ScopedSpaceDashboard[]> {
  assertScopedId(accountId, "Dashboard expected accountId");
  if (spaceIds !== undefined) {
    if (spaceIds.length > 200 || new Set(spaceIds).size !== spaceIds.length) throw new BridgeValidationError("Invalid dashboard Space selection");
    spaceIds.forEach((id) => assertScopedId(id, "Dashboard selected spaceId"));
  }
  const spaces = parseScopedSpacesDashboard(await (spaceIds === undefined ? invoke("scoped_spaces_dashboard") : invoke("scoped_spaces_dashboard", { spaceIds })), accountId);
  if (spaceIds !== undefined && spaces.some((space) => !spaceIds.includes(space.spaceId))) throw new BridgeValidationError("Unexpected dashboard Space");
  return spaces;
}
