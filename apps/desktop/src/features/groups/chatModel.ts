import type { ScopedSpaceDashboard } from "../../bridge/scopedSpacesDashboardBridge";
import type { NotificationPreferences } from "../../app/notifications/notificationPreferences";
import { channelMuteKey } from "../../app/notifications/notificationPreferences";
import { matchRange } from "../../shared/ui/primitive/HubCombobox";

export type ChatMode = "spaces" | "lite";
export type ChatKey = `dm:${string}` | `group:${string}`;
export interface ChatPreferences {
  version: 1; mode: ChatMode | null; pinned: ChatKey[]; archived: ChatKey[]; muted: ChatKey[];
  lastChat: ChatKey | null; lastSpace: string | null;
}
export const freshChatPreferences = (): ChatPreferences => ({ version: 1, mode: null, pinned: [], archived: [], muted: [], lastChat: null, lastSpace: null });
export function isChatKey(value: unknown): value is ChatKey { return typeof value === "string" && /^(dm|group):[a-f0-9]{64}$/u.test(value); }
export function parseChatPreferences(value: unknown): ChatPreferences | null {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return null;
  const v = value as Record<string, unknown>;
  if (Object.keys(v).sort().join() !== "archived,lastChat,lastSpace,mode,muted,pinned,version" || v.version !== 1
    || (v.mode !== null && v.mode !== "lite" && v.mode !== "spaces")
    || (v.lastChat !== null && !isChatKey(v.lastChat))
    || (v.lastSpace !== null && (typeof v.lastSpace !== "string" || !/^\/spaces(?:\/[a-f0-9]{64}(?:\/channels\/[a-f0-9]{64})?)?$/u.test(v.lastSpace)))) return null;
  for (const key of ["pinned", "archived", "muted"] as const) {
    const list = v[key];
    if (!Array.isArray(list) || list.length > 512 || !list.every(isChatKey) || new Set(list).size !== list.length) return null;
  }
  return v as unknown as ChatPreferences;
}
export interface ChatRow { key: ChatKey; name: string; preview: string | null; updatedAt: number | null; unread: number | null; partial: boolean; locked?: boolean; }
/** One view's chats (archived or not): pinned first, then the newest; a query matches a name or a preview, case and accents aside. */
export function orderedChats<T extends ChatRow>(rows: readonly T[], prefs: ChatPreferences, query: string, archived: boolean, options: { lockedOnly?: boolean; lockedKeys?: ReadonlySet<ChatKey> } = {}): T[] {
  const searching = query.trim() !== "";
  const ranks = new Map(prefs.pinned.map((key, rank) => [key, rank]));
  const locked = (row: T) => options.lockedKeys !== undefined ? options.lockedKeys.has(row.key) : row.locked === true;
  return rows.filter(row => options.lockedOnly === true ? locked(row) : !locked(row))
    .filter(row => options.lockedOnly === true || prefs.archived.includes(row.key) === archived)
    .filter(row => !searching || matchRange(row.name, query) !== null || (row.preview !== null && matchRange(row.preview, query) !== null))
    .sort((a,b) => (ranks.get(a.key) ?? Infinity) - (ranks.get(b.key) ?? Infinity)
      || (b.updatedAt ?? -1) - (a.updatedAt ?? -1) || (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
}
/** The archived chats that still exist (a deleted or left chat drops out): the archive entry shows only while one does. */
export function archivedChats<T extends ChatRow>(rows: readonly T[], prefs: ChatPreferences): T[] {
  return rows.filter(row => prefs.archived.includes(row.key));
}
export interface ModeCount { count: number; partial: boolean; }
export function spaceNotificationCount(spaces: readonly ScopedSpaceDashboard[], prefs: NotificationPreferences, levels: Readonly<Record<string,"all"|"mentions">>, complete: boolean): ModeCount {
  const total: ModeCount = { count: 0, partial: !complete };
  for (const space of spaces) {
    if (prefs.mutedSpaces.includes(space.spaceId)) continue;
    const level = levels[space.spaceId] ?? (space.memberCount >= 100 ? "mentions" : "all");
    for (const channel of space.channels) {
      if (prefs.mutedChannels.includes(channelMuteKey(space.spaceId, channel.channelId))) continue;
      total.count += level === "mentions" ? channel.mentionCount : channel.unreadCount;
      total.partial ||= channel.mentionsPartial;
    }
  }
  return total;
}
export function badgeLabel(value: ModeCount, locale: string): string | null {
  if (value.count === 0) return value.partial ? "…" : null;
  return value.count > 99 ? "99+" : `${new Intl.NumberFormat(locale).format(value.count)}${value.partial ? "+" : ""}`;
}
export function chatRoute(key: ChatKey): string { return key.startsWith("group:") ? `/messages/groups/${key.slice(6)}` : `/messages/classic/${key.slice(3)}`; }

/**
 * A held group preview is reused only while both its create and the group's
 * store revision are unchanged: an edit keeps the create id but moves the
 * revision, so the preview is read again instead of showing the old text.
 */
export function reusableGroupPreview<T extends { createOperationId: string; content: { kind: string } }>(
  held: T | undefined, heldRevision: number | undefined, group: { previewOperationId: string | null; revision: number },
): T | null {
  return held !== undefined && heldRevision === group.revision && held.createOperationId === group.previewOperationId
    && held.content.kind === "available" ? held : null;
}
