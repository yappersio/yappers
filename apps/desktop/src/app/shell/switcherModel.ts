// The switcher model (design-system 9.5, owner decision D12: the Dock merges
// into the switcher). Pure: the items, in order, from the Dock document, the
// Space list and what is known about each Space.
//   1. The Dock document's pins, then its ordered entries and groups
//      (`dock.pinned`, `dock.order`, `dock.folders`), resolved through the
//      existing `deriveDockEntityTargets` (Spaces, accepted people, devices).
//   2. Every other Space the account is a member of, in Space-list order.
//   3. The `create` and `join` items.
// Nothing here claims a fact the stores do not hold: unread totals exist only
// for Spaces whose channel list is cached, and voice is live only when this
// device is in the Space's voice channel.

import type { ContactSnapshot, DeviceSnapshot } from "../../bridge/backend";
import type { ScopedChannelSummary, ScopedSpaceAvatarSummary, ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { deriveDockEntityTargets, type DockEntityTarget } from "../../features/dock/dockRegistry";
import { entityRefKey, type PersistedEntityRef } from "../../shared/entities/EntityRef";
import type { PlaceRef } from "../../state/appearance/spaceArtStore";
import type { DockLayout } from "../../state/layout/schema";

interface ItemBase {
  /** Stable across renders and positions: `space:<id>`, `contact:<id>`, `group:<id>`, `create`, `join`. */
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
  owner: boolean;
  canManage: boolean;
}

export interface SwitcherPersonItem extends ItemBase, EntityPlacement {
  kind: "person";
  accountId: string;
  name: string | null;
}

export interface SwitcherDeviceItem extends ItemBase, EntityPlacement {
  kind: "device";
  deviceId: string;
  deviceGeneration: number;
  status: DeviceSnapshot["status"];
  isLocal: boolean;
}

export type SwitcherEntityItem = SwitcherSpaceItem | SwitcherPersonItem | SwitcherDeviceItem;

export interface SwitcherGroupItem extends ItemBase {
  kind: "group";
  folderId: string;
  label: string;
  children: SwitcherEntityItem[];
}

export interface SwitcherActionItem extends ItemBase {
  kind: "create" | "join";
}

export type SwitcherItem = SwitcherEntityItem | SwitcherGroupItem | SwitcherActionItem;

/** A Space, person or device: an item with a place in the Dock document. */
export function isEntityItem(item: SwitcherItem): item is SwitcherEntityItem {
  return item.kind === "space" || item.kind === "person" || item.kind === "device";
}

/** What the stores know about one Space, beyond its summary. */
export interface SpaceFacts {
  channels: readonly ScopedChannelSummary[] | null;
  refreshing: boolean;
}

export interface SwitcherInput {
  dock: DockLayout | null;
  spaces: readonly ScopedSpaceSummary[];
  contacts: readonly ContactSnapshot[];
  devices: readonly DeviceSnapshot[];
  facts: ReadonlyMap<string, SpaceFacts>;
  /** The Space this device is in voice in, or null. */
  voiceSpaceId: string | null;
  places: (spaceId: string) => PlaceRef;
  codes: ReadonlyMap<string, string>;
}

/** Unread messages across a Space's text channels, or null while its list is not cached. */
export function spaceUnread(channels: readonly ScopedChannelSummary[] | null): number | null {
  if (channels === null) return null;
  return channels.reduce((total, channel) => (channel.channelType === "text" ? total + channel.unreadCount : total), 0);
}

function entityItem(
  target: DockEntityTarget,
  placement: Omit<EntityPlacement, "ref">,
  input: SwitcherInput,
  summaries: ReadonlyMap<string, ScopedSpaceSummary>,
): SwitcherEntityItem | null {
  const ref = target.ref;
  const id = entityRefKey(ref);
  switch (target.kind) {
    case "space": {
      const summary = summaries.get(target.space.spaceId);
      if (summary === undefined) return null;
      return spaceItem(summary, { ...placement, ref }, input);
    }
    case "contact":
      return {
        kind: "person",
        id,
        ref,
        ...placement,
        accountId: target.contact.accountId,
        name: target.contact.profile?.displayName ?? null,
      };
    case "device":
      return {
        kind: "device",
        id,
        ref,
        ...placement,
        deviceId: target.device.deviceId,
        deviceGeneration: target.device.deviceGeneration,
        status: target.device.status,
        isLocal: target.device.isLocal,
      };
  }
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
    owner: summary.isOwner,
    canManage: summary.isOwner || summary.isAdmin || summary.permissions.includes("manage_space"),
  };
}

/** The switcher's items in order (design-system 9.5). */
export function buildSwitcherItems(input: SwitcherInput): SwitcherItem[] {
  const members = input.spaces.filter((space) => space.isMember);
  const summaries = new Map(members.map((space) => [space.spaceId, space]));
  const targets = deriveDockEntityTargets({ contacts: input.contacts, devices: input.devices, spaces: members });
  const items: SwitcherItem[] = [];
  const shown = new Set<string>();

  const place = (ref: PersistedEntityRef, pinned: boolean, folderId: string | null): SwitcherEntityItem | null => {
    const key = entityRefKey(ref);
    const target = targets.get(key);
    if (target === undefined || shown.has(key)) return null;
    const item = entityItem(target, { pinned, folderId, docked: true }, input, summaries);
    if (item !== null) shown.add(key);
    return item;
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
          .filter((child): child is SwitcherEntityItem => child !== null);
        if (children.length > 0) {
          items.push({ kind: "group", id: `group:${ref.folderId}`, folderId: ref.folderId, label: folder.label, children });
        }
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

  items.push({ kind: "create", id: "create" }, { kind: "join", id: "join" });
  return items;
}

/** Every Space item, groups flattened, in switcher order: the order Ctrl+1 to 9 and Ctrl+Alt+Up/Down follow. */
export function switcherSpaceOrder(items: readonly SwitcherItem[]): SwitcherSpaceItem[] {
  const spaces: SwitcherSpaceItem[] = [];
  for (const item of items) {
    if (item.kind === "space") spaces.push(item);
    else if (item.kind === "group") {
      for (const child of item.children) if (child.kind === "space") spaces.push(child);
    }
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
