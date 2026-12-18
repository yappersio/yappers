import type {
  McpGrantKey, McpScope, McpStatus, McpSwitches, McpTarget,
} from "../../bridge/localBotMcpBridge";
import { shortId } from "../../shared/format/shortId";

export type ScopeSide = "include" | "exclude";
export type TargetKind = McpTarget["kind"];

/** Every kind the editor offers, in the order of its picker. */
export const TARGET_KINDS: readonly TargetKind[] = [
  "all_spaces", "space", "channel", "role", "person", "all_dms", "dm", "owner",
];

const OWNER_KINDS: readonly TargetKind[] = ["all_dms", "dm", "person"];

/** The kinds a permission may name: the owner's own DMs are never about Spaces or roles. */
export function kindsFor(grant: McpGrantKey): readonly TargetKind[] {
  return isOwnerGrant(grant) ? OWNER_KINDS : TARGET_KINDS;
}

/** The permissions over the person's own DMs (not the bot's). */
export function isOwnerGrant(grant: McpGrantKey): boolean {
  return grant === "owner_read" || grant === "owner_reply";
}

export interface ScopePerson {
  account: string;
  name: string;
}

export interface ScopeSpace {
  id: string;
  name: string;
  channels: { id: string; name: string }[];
  roles: { id: string; name: string }[];
}

/** The names the app knows; an id missing here shows as a short id. */
export interface ScopeDirectory {
  spaces: ScopeSpace[];
  people: ScopePerson[];
}

/**
 * What a permission's editor and chips can name: a bot permission names the bot's own Spaces
 * and friends; a permission over the person's own DMs names that person's friends only.
 */
export function directoryFor(
  grant: McpGrantKey, bot: ScopeDirectory, ownerFriends: ScopePerson[],
): ScopeDirectory {
  return isOwnerGrant(grant) ? { spaces: [], people: ownerFriends } : bot;
}

/** The fixed words and patterns of the chips, from the catalog. */
export interface ChipWords {
  allSpaces: string;
  allDms: string;
  owner: string;
  dmWith(name: string): string;
  channelIn(channel: string, space: string): string;
  roleIn(role: string, space: string): string;
}

export function targetKey(target: McpTarget): string {
  switch (target.kind) {
    case "all_dms":
    case "all_spaces":
    case "owner": return target.kind;
    case "dm":
    case "person": return `${target.kind}:${target.account}`;
    case "space": return `space:${target.space}`;
    case "channel": return `channel:${target.space}:${target.channel}`;
    case "role": return `role:${target.space}:${target.role}`;
  }
}

/** One lookup table for all chips in this directory, including excluded targets. */
export function indexDirectory(directory: ScopeDirectory) {
  const people = new Map(directory.people.map(({account, name}) => [account, name]));
  const spaces = new Map(directory.spaces.map((space) => [space.id, {
    name: space.name,
    channels: new Map(space.channels.map(({id, name}) => [id, name])),
    roles: new Map(space.roles.map(({id, name}) => [id, name])),
  }]));
  return { people, spaces };
}

export function chipLabel(target: McpTarget, directory: ReturnType<typeof indexDirectory>, words: ChipWords): string {
  const person = (account: string) => directory.people.get(account) ?? shortId(account);
  const spaceName = (id: string) => directory.spaces.get(id)?.name ?? shortId(id);
  switch (target.kind) {
    case "all_dms": return words.allDms;
    case "all_spaces": return words.allSpaces;
    case "owner": return words.owner;
    case "dm": return words.dmWith(person(target.account));
    case "person": return person(target.account);
    case "space": return spaceName(target.space);
    case "channel": {
      const name = directory.spaces.get(target.space)?.channels.get(target.channel);
      return words.channelIn(name ?? shortId(target.channel), spaceName(target.space));
    }
    case "role": {
      const name = directory.spaces.get(target.space)?.roles.get(target.role);
      return words.roleIn(name ?? shortId(target.role), spaceName(target.space));
    }
  }
}

/** The targets appended to the list, skipping any it already holds. */
export function addTargets(list: McpTarget[], added: McpTarget[]): McpTarget[] {
  const seen = new Set(list.map(targetKey));
  const next = [...list];
  for (const target of added) {
    const key = targetKey(target);
    if (seen.has(key)) continue;
    seen.add(key);
    next.push(target);
  }
  return next;
}

export function removeTarget(list: McpTarget[], target: McpTarget): McpTarget[] {
  const key = targetKey(target);
  return list.filter((item) => targetKey(item) !== key);
}

function sameTargets(a: McpTarget[], b: McpTarget[]): boolean {
  const keys = new Set(a.map(targetKey));
  return keys.size === new Set(b.map(targetKey)).size && b.every((item) => keys.has(targetKey(item)));
}

export function sameScope(a: McpScope, b: McpScope): boolean {
  return sameTargets(a.include, b.include) && sameTargets(a.exclude, b.exclude);
}

/** The switches as the backend holds them now, with one change on top. */
export function toSwitches(status: McpStatus, change: Partial<McpSwitches>): McpSwitches {
  const { settings } = status;
  return {
    grants: settings.grants,
    wakeMentionsOnly: settings.wake_mentions_only,
    historyDays: settings.history_days,
    allChannels: settings.all_channels,
    approvalDestructive: settings.approval_destructive,
    fileFolders: settings.file_folders,
    createYappAskFirst: settings.create_yapp_ask_first,
    ...change,
  };
}

/** The grants with one permission's scope replaced. */
export function withScope(status: McpStatus, grant: McpGrantKey, scope: McpScope): McpSwitches["grants"] {
  return { ...status.settings.grants, [grant]: scope };
}

export interface PickGroup {
  /** The Space a group of channels or roles belongs to; `null` for a flat list. */
  space: string | null;
  options: { label: string; target: McpTarget }[];
}

/** Whether a kind is added by choosing from a list (the rest are one target each). */
export function needsPick(kind: TargetKind): boolean {
  return kind === "space" || kind === "channel" || kind === "role" || kind === "person" || kind === "dm";
}

/** The things the app can offer for a kind that is picked from a list. */
export function pickGroups(kind: TargetKind, directory: ScopeDirectory): PickGroup[] {
  switch (kind) {
    case "space":
      return [{
        space: null,
        options: directory.spaces.map((space) => ({
          label: space.name, target: { kind: "space", space: space.id },
        })),
      }];
    case "channel":
      return directory.spaces.filter((space) => space.channels.length > 0).map((space) => ({
        space: space.name,
        options: space.channels.map((channel) => ({
          label: `#${channel.name}`, target: { kind: "channel", space: space.id, channel: channel.id },
        })),
      }));
    case "role":
      return directory.spaces.filter((space) => space.roles.length > 0).map((space) => ({
        space: space.name,
        options: space.roles.map((role) => ({
          label: role.name, target: { kind: "role", space: space.id, role: role.id },
        })),
      }));
    case "person":
    case "dm":
      return [{
        space: null,
        options: directory.people.map((person) => ({
          label: person.name, target: { kind, account: person.account },
        })),
      }];
    default: return [];
  }
}

/** The one target of a kind that needs no choosing. */
export function fixedTarget(kind: TargetKind): McpTarget | null {
  return kind === "all_spaces" || kind === "all_dms" || kind === "owner" ? { kind } : null;
}
