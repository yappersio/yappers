// The switcher model (design-system 9.5, owner decision D12 as amended on
// 2026-09-26: the switcher holds Spaces only). Pure: the items, in order,
// from the Dock document, the Space list and what is known about each Space.
//   1. The Dock document's pinned Spaces, then its ordered Spaces and Space
//      groups (`dock.pinned`, `dock.order`, `dock.folders`), resolved through
//      `deriveDockEntityTargets`.
//   2. Every other Space the account is a member of, in Space-list order.
//   3. The Spaces still syncing: listed by the account's directory, nothing
//      of them on this device yet (ADR 0055 decision 63). They show as
//      syncing under the name the account's backup gave them, or a stand-in,
//      are never hidden, and are skipped by the Space shortcuts; activating
//      one opens its status (0.0.1 test #75).
//   4. The joins this device asked for and that are not answered yet (waiting
//      for an admin, for a member to come online, or declined): they show as
//      pending Spaces, under the link's name or a stand-in, with their own
//      status (never a sync state); activating one opens the pending join's
//      status. They are skipped by the Space shortcuts.
//   5. The `create` and `join` items.
// People and devices are reached through Messages, People and Devices.
// Nothing here claims a fact the stores do not hold: unread totals exist only
// for Spaces whose channel list is cached, and voice is live only when this
// device is in the Space's voice channel.

import type {
  ScopedChannelSummary,
  ScopedSpaceAvatarSummary,
  ScopedSpaceSummary,
  ScopedSyncingSpace,
  ScopedSyncingState,
} from "../../bridge/scopedSpacesBridge";
import type { ScopedPendingJoin } from "../../bridge/scopedJoinBridge";
import { deriveDockEntityTargets } from "../../features/dock/dockRegistry";
import { scopedMayMirror } from "../../features/scopedSpaces/scopedSpaceCapabilities";
import { entityRefKey, type PersistedEntityRef } from "../../shared/entities/EntityRef";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import type { DockLayout } from "../../state/layout/schema";
import { syncingSpaceName } from "./syncingSpaceModel";

interface ItemBase {
  /** Stable across renders and positions: `space:<id>`, `group:<id>`, `create`, `join`. */
  id: string;
}

interface EntityPlacement {
  ref: PersistedEntityRef;
  /** Pinned in the Dock document. */
  pinned: boolean;
  /** The group holding the item, when it sits inside one. */
  folderId: string | null;
  /** The item has a place in the Dock document (it can move, join or leave a group). */
  docked: boolean;
}

export interface SwitcherSpaceItem extends ItemBase, EntityPlacement {
  kind: "space";
  spaceId: string;
  name: string;
  place: PlaceRef;
  code: string;
  avatar: ScopedSpaceAvatarSummary | null;
  /** Channels the backend reported for the Space. */
  channelCount: number;
  /** Unread messages in text channels; `null` while the channel list is not cached. */
  unread: number | null;
  /** Items that need the user (none are reported yet); `null` when unknown. */
  attention: number | null;
  /** This device is in the Space's voice channel; `null` when nothing is known. */
  voiceLive: boolean | null;
  refreshing: boolean;
  /**
   * How this device is getting on with a Space it holds nothing of yet
   * (`connecting`, `noPeerReachable`, `unreachable`); `null` once the Space is here. A
   * syncing item has its backup's name or a stand-in, and no code or facts.
   */
  syncing: ScopedSyncingState | null;
  /** This item is a join request that is not answered yet, not a Space here yet. */
  pendingJoin?: boolean;
  /** What the pending join waits for (`null` for a Space that is here). */
  pendingJoinState?: PendingJoinState | null;
  owner: boolean;
  canManage: boolean;
  /** The local account may mirror the Space (`scopedMayMirror`), so its menu offers the mirror switch. */
  canMirror: boolean;
}

/** How a join request stands: asked and waiting for an admin, waiting for any member to come online, or refused. */
export type PendingJoinState = "waiting" | "waitingForMember" | "declined";

/** The pending state of one of this device's join requests (pure). */
export function pendingJoinKind(join: Pick<ScopedPendingJoin, "status" | "waitingForMember">): PendingJoinState {
  if (join.status === "declined") return "declined";
  return join.waitingForMember ? "waitingForMember" : "waiting";
}

export interface SwitcherGroupItem extends ItemBase {
  kind: "group";
  folderId: string;
  label: string;
  children: SwitcherSpaceItem[];
  /**
   * The folder tile's badge facts, from its Spaces: unread messages summed over
   * the children whose channel list is cached (`null` while none is), and
   * whether any of them refreshes. The Space count is `children.length`.
   */
  unread: number | null;
  refreshing: boolean;
}

export interface SwitcherActionItem extends ItemBase {
  kind: "create" | "join";
}

export type SwitcherItem = SwitcherSpaceItem | SwitcherGroupItem | SwitcherActionItem;

/** What the stores know about one Space, beyond its summary. */
export interface SpaceFacts {
  channels: readonly ScopedChannelSummary[] | null;
  refreshing: boolean;
}

export interface SwitcherInput {
  dock: DockLayout | null;
  spaces: readonly ScopedSpaceSummary[];
  /** The Space list's syncing entries (ADR 0055 decision 63). */
  syncing: readonly ScopedSyncingSpace[];
  /** The stand-in name of a syncing Space its backup did not name. */
  syncingName: string;
  /** This device's own join requests that wait for a member (#165). */
  pendingJoins: readonly ScopedPendingJoin[];
  /** The stand-in name of a pending join its link did not name. */
  pendingJoinName: string;
  facts: ReadonlyMap<string, SpaceFacts>;
  /** The Space this device is in voice in, or null. */
  voiceSpaceId: string | null;
  places: (spaceId: string) => PlaceRef;
  codes: ReadonlyMap<string, string>;
}

/** Unread messages across a Space's text and forum channels, or null while its list is not cached. */
export function spaceUnread(channels: readonly ScopedChannelSummary[] | null): number | null {
  if (channels === null) return null;
  return channels.reduce((total, channel) => (channel.channelType === "text" || channel.channelType === "forum" ? total + channel.unreadCount : total), 0);
}

function spaceItem(summary: ScopedSpaceSummary, placement: EntityPlacement, input: SwitcherInput): SwitcherSpaceItem {
  const facts = input.facts.get(summary.spaceId);
  return {
    kind: "space",
    id: `space:${summary.spaceId}`,
    ...placement,
    spaceId: summary.spaceId,
    name: summary.name,
    place: input.places(summary.spaceId),
    code: input.codes.get(summary.spaceId) ?? "",
    avatar: summary.avatar,
    channelCount: summary.channelCount,
    unread: spaceUnread(facts?.channels ?? null),
    attention: null,
    voiceLive: input.voiceSpaceId === summary.spaceId ? true : null,
    refreshing: facts?.refreshing ?? false,
    syncing: null,
    pendingJoin: false,
    pendingJoinState: null,
    owner: summary.isOwner,
    canManage: summary.isOwner || summary.isAdmin || summary.permissions.includes("manage_space"),
    canMirror: scopedMayMirror(summary),
  };
}

/** A Space the directory lists that this device holds nothing of yet. */
function syncingItem(entry: ScopedSyncingSpace, input: SwitcherInput): SwitcherSpaceItem {
  return {
    kind: "space",
    id: `space:${entry.spaceId}`,
    ref: { kind: "space", spaceId: entry.spaceId },
    pinned: false,
    folderId: null,
    docked: false,
    spaceId: entry.spaceId,
    name: syncingSpaceName(entry, input.syncingName),
    place: input.places(entry.spaceId),
    code: "",
    avatar: null,
    channelCount: 0,
    unread: null,
    attention: null,
    voiceLive: null,
    refreshing: false,
    syncing: entry.state,
    pendingJoin: false,
    pendingJoinState: null,
    owner: false,
    canManage: false,
    canMirror: false,
  };
}

/** A join request that is not answered yet: a pending Space with its own status. */
function pendingJoinItem(entry: ScopedPendingJoin, input: SwitcherInput): SwitcherSpaceItem {
  return {
    kind: "space",
    id: `space:${entry.spaceId}`,
    ref: { kind: "space", spaceId: entry.spaceId },
    pinned: false,
    folderId: null,
    docked: false,
    spaceId: entry.spaceId,
    name: entry.spaceName ?? input.pendingJoinName,
    place: input.places(entry.spaceId),
    code: "",
    avatar: null,
    channelCount: 0,
    unread: null,
    attention: null,
    voiceLive: null,
    refreshing: false,
    syncing: null,
    pendingJoin: true,
    pendingJoinState: pendingJoinKind(entry),
    owner: false,
    canManage: false,
    canMirror: false,
  };
}

/** A folder's item: its Spaces and the badge facts summed over them. */
function groupItem(folderId: string, label: string, children: SwitcherSpaceItem[]): SwitcherGroupItem {
  const known = children.filter((child) => child.unread !== null);
  return {
    kind: "group",
    id: `group:${folderId}`,
    folderId,
    label,
    children,
    unread: known.length === 0 ? null : known.reduce((total, child) => total + (child.unread ?? 0), 0),
    refreshing: children.some((child) => child.refreshing),
  };
}

/** The switcher's items in order (design-system 9.5). */
export function buildSwitcherItems(input: SwitcherInput): SwitcherItem[] {
  const members = input.spaces.filter((space) => space.isMember);
  const summaries = new Map(members.map((space) => [space.spaceId, space]));
  const targets = deriveDockEntityTargets({ spaces: members });
  const items: SwitcherItem[] = [];
  const shown = new Set<string>();

  const place = (ref: PersistedEntityRef, pinned: boolean, folderId: string | null): SwitcherSpaceItem | null => {
    const key = entityRefKey(ref);
    const target = targets.get(key);
    const summary = target === undefined ? undefined : summaries.get(target.space.spaceId);
    if (target === undefined || summary === undefined || shown.has(key)) return null;
    shown.add(key);
    return spaceItem(summary, { ref: target.ref, pinned, folderId, docked: true }, input);
  };

  if (input.dock !== null) {
    for (const ref of input.dock.pinned) {
      const item = place(ref, true, null);
      if (item !== null) items.push(item);
    }
    for (const ref of input.dock.order) {
      if (ref.kind === "folder") {
        const folder = input.dock.folders[ref.folderId];
        if (folder === undefined) continue;
        const children = folder.children
          .map((child) => place(child, false, ref.folderId))
          .filter((child): child is SwitcherSpaceItem => child !== null);
        if (children.length > 0) items.push(groupItem(ref.folderId, folder.label, children));
        continue;
      }
      const item = place(ref, false, null);
      if (item !== null) items.push(item);
    }
  }

  for (const summary of members) {
    const ref: PersistedEntityRef = { kind: "space", spaceId: summary.spaceId };
    if (shown.has(entityRefKey(ref))) continue;
    shown.add(entityRefKey(ref));
    items.push(spaceItem(summary, { ref, pinned: false, folderId: null, docked: false }, input));
  }

  for (const entry of input.syncing) {
    const key = entityRefKey({ kind: "space", spaceId: entry.spaceId });
    if (shown.has(key)) continue;
    shown.add(key);
    items.push(syncingItem(entry, input));
  }

  // A join request waits here until it is answered: the same id turns into the
  // Space itself (the `shown` check keeps one entry), or the row leaves.
  for (const entry of input.pendingJoins) {
    const key = entityRefKey({ kind: "space", spaceId: entry.spaceId });
    if (shown.has(key)) continue;
    shown.add(key);
    items.push(pendingJoinItem(entry, input));
  }

  items.push({ kind: "create", id: "create" }, { kind: "join", id: "join" });
  return items;
}

/**
 * Every Space item that is here, groups flattened, in switcher order: the
 * order Ctrl+1 to 9 and Ctrl+Alt+Up/Down follow (syncing Spaces and pending joins are skipped).
 */
export function switcherSpaceOrder(items: readonly SwitcherItem[]): SwitcherSpaceItem[] {
  const spaces: SwitcherSpaceItem[] = [];
  for (const item of items) {
    if (item.kind === "space" && item.syncing === null && !item.pendingJoin) spaces.push(item);
    else if (item.kind === "group") spaces.push(...item.children);
  }
  return spaces;
}

/** The Space `delta` steps from `currentSpaceId` in switcher order, wrapping; the first one from outside any Space. */
export function adjacentSpace(
  spaces: readonly SwitcherSpaceItem[],
  currentSpaceId: string | null,
  delta: 1 | -1,
): SwitcherSpaceItem | null {
  if (spaces.length === 0) return null;
  const index = spaces.findIndex((space) => space.spaceId === currentSpaceId);
  if (index === -1) return delta === 1 ? spaces[0] : spaces[spaces.length - 1];
  return spaces[(index + delta + spaces.length) % spaces.length];
}
