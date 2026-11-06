// Pure view model of a Space's members panel (design-system 10.4, plan 7.10):
// who each member is (their name, their standing, their presence and this
// device's live path to them), how the panel groups them in the applied
// experience, and the fixed geometry its windowed list lays them out with.
// No React, store or bridge calls: plain functions over the member list, the
// Space's roles and the `scoped_space_presence` answer.
//
// The six concept mockups group the members differently, and the mockup
// wins (wave-3 rule): Open Sky, Aperture, Horizon, Pixel City and Relay
// split who is online from who is not; Night Transit's Peers panel splits
// the online ones by how this device reaches them (direct, through a relay).
// Honesty (design-system Appendix B): presence says only online or not and
// when a member was last seen, and only while it is known; the path and the
// round trip exist only for a member this device holds a live session with.
// Before presence answers, the panel shows one "Members" group with no
// online claim at all.

import type { ScopedMemberPresence, ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import type { ExperienceId } from "../../shared/theme/experiences";

import { resolveMemberLook, type ResolvedMemberLook } from "./roleLookModel";
import { scopedMemberRoles } from "./scopedRoleModel";
import { scopedAuthor, type ScopedAuthorKind, type ScopedAuthorNaming } from "./scopedTimelineAdapter";

/** Online now, not online, or not known yet (presence has not answered, or leaves the member out). */
export type MemberPresence = "online" | "offline" | "unknown";

/** How this device reaches an online member it holds a live session with. */
export type MemberPath = "direct" | "relayed" | "unknown";

export interface MemberView {
  accountId: string;
  /** A friend's display name, the reader's own name or "You", else the account id's 12-character prefix. */
  name: string;
  nameKind: ScopedAuthorKind;
  isLocal: boolean;
  isOwner: boolean;
  isAdmin: boolean;
  mirror?: boolean;
  /** The Space's roles the member holds, in the Space's role order (empty until the roles are loaded). */
  roles: readonly ScopedRoleSummary[];
  /** What the member's name wears and which hoisted role groups it (test round 1, T10). */
  look: ResolvedMemberLook;
  presence: MemberPresence;
  /** The member's newest signed announcement; `null` when hidden, never seen, or unknown. */
  lastSeenMs: number | null;
  /** This device's live session with the member; `null` without one. */
  path: MemberPath | null;
  /** That session's measured round trip, when presence has one. */
  rttMs: number | null;
  member: ScopedSpaceMember;
}

/** What presence says of one member: the fields of its view that a presence refresh can change. */
type MemberPresenceFacts = Pick<MemberView, "presence" | "lastSeenMs" | "path" | "rttMs" | "mirror">;

function presenceIndex(presence: ScopedSpacePresence | null): ReadonlyMap<string, ScopedMemberPresence> {
  const byAccount = new Map<string, ScopedMemberPresence>();
  for (const row of presence?.members ?? []) byAccount.set(row.accountId, row);
  return byAccount;
}

function memberPresenceFacts(
  member: ScopedSpaceMember,
  presence: ScopedSpacePresence | null,
  byAccount: ReadonlyMap<string, ScopedMemberPresence>,
): MemberPresenceFacts {
  const row = byAccount.get(member.accountId);
  let state: MemberPresence = "unknown";
  if (presence !== null) {
    const online = member.isLocal ? presence.sharing : row?.online === true;
    state = online ? "online" : "offline";
  }
  const link = state === "online" && !member.isLocal ? (row?.link ?? null) : null;
  return {
    ...(row?.mirror === undefined ? {} : { mirror: state === "online" && row.mirror }),
    presence: state,
    lastSeenMs: state === "offline" ? (row?.lastSeenMs ?? null) : null,
    path: link?.path ?? null,
    rttMs: link?.rttMs ?? null,
  };
}

function memberView(
  member: ScopedSpaceMember,
  facts: MemberPresenceFacts,
  naming: ScopedAuthorNaming,
  roles: readonly ScopedRoleSummary[],
): MemberView {
  const own = naming.localName?.trim() ?? "";
  const author = member.isLocal
    ? { name: own.length > 0 ? own : naming.youLabel, kind: "self" as const }
    : scopedAuthor(member.accountId, naming);
  const { mirror, ...rest } = facts;
  return {
    accountId: member.accountId,
    name: author.name,
    nameKind: author.kind,
    isLocal: member.isLocal,
    isOwner: member.isOwner,
    isAdmin: member.isAdmin,
    ...(mirror === undefined ? {} : { mirror }),
    roles: scopedMemberRoles(member, roles),
    look: resolveMemberLook(member.roleIds, roles),
    ...rest,
    member,
  };
}

/** `view` with `facts`: the same object when presence says the same of it. */
function withPresenceFacts(view: MemberView, facts: MemberPresenceFacts): MemberView {
  if (
    view.presence === facts.presence &&
    view.lastSeenMs === facts.lastSeenMs &&
    view.path === facts.path &&
    view.rttMs === facts.rttMs &&
    view.mirror === facts.mirror
  ) {
    return view;
  }
  const { mirror: _mirror, ...rest } = view;
  return { ...rest, ...facts };
}

/**
 * Each member of the Space as the panel names and places it (pure). The
 * local account's row is this device's own, never a peer's word: online
 * while this device runs and shares its status (`presence.sharing`),
 * whatever its network row says, so a network that restarts never moves the
 * reader between the groups. Every other row is that member's announcement.
 */
export function memberViews(
  members: readonly ScopedSpaceMember[],
  presence: ScopedSpacePresence | null,
  naming: ScopedAuthorNaming,
  roles: readonly ScopedRoleSummary[],
): MemberView[] {
  const byAccount = presenceIndex(presence);
  return members.map((member) => memberView(member, memberPresenceFacts(member, presence, byAccount), naming, roles));
}

/**
 * `next`, or `previous` when it holds the same items in the same order: a refresh that changed no
 * row keeps the list's identity, so the panel does not group and sort it again.
 */
export function stableList<T>(previous: readonly T[] | null, next: T[]): T[] {
  if (previous === null || previous.length !== next.length) return next;
  for (let index = 0; index < next.length; index += 1) if (previous[index] !== next[index]) return next;
  return previous as T[];
}

/**
 * `memberViews` that keeps each member's view object while nothing it is
 * made from changed (the member row, presence, naming and roles), so a list
 * update re-renders only the rows that did change (their rows are memoized).
 * A presence refresh alone (R4-D-02) redoes no name or role: each held view
 * only takes its own presence facts, and stays the same object when those
 * are the same; when no row changed, the list itself is the last one.
 */
export function createMemberViewCache(): typeof memberViews {
  let last: {
    presence: ScopedSpacePresence | null;
    naming: ScopedAuthorNaming;
    roles: readonly ScopedRoleSummary[];
    views: WeakMap<ScopedSpaceMember, MemberView>;
    result: MemberView[];
  } | null = null;
  return (members, presence, naming, roles) => {
    const sameNames =
      last !== null &&
      last.roles === roles &&
      last.naming.localAccountId === naming.localAccountId &&
      last.naming.localName === naming.localName &&
      last.naming.youLabel === naming.youLabel &&
      last.naming.contacts === naming.contacts &&
      last.naming.memberNames === naming.memberNames;
    const previous = sameNames && last !== null ? last.views : new WeakMap<ScopedSpaceMember, MemberView>();
    const samePresence = sameNames && last?.presence === presence;
    let byAccount: ReadonlyMap<string, ScopedMemberPresence> | null = null;
    const factsOf = (member: ScopedSpaceMember) =>
      memberPresenceFacts(member, presence, (byAccount ??= presenceIndex(presence)));
    const views = new WeakMap<ScopedSpaceMember, MemberView>();
    const result = members.map((member) => {
      const held = previous.get(member);
      const view =
        held === undefined
          ? memberView(member, factsOf(member), naming, roles)
          : samePresence
            ? held
            : withPresenceFacts(held, factsOf(member));
      views.set(member, view);
      return view;
    });
    const stable = stableList(last?.result ?? null, result);
    last = { presence, naming, roles, views, result: stable };
    return stable;
  };
}

/**
 * The groups a panel shows. `all` is the one group before presence answers; `role` is the group
 * of a hoisted role's online members (test round 1, T10), one per such role.
 */
export type MemberSectionId =
  | "all"
  | "online"
  | "direct"
  | "relayed"
  | "reachable"
  | "offline"
  | "role";

export type MemberSection =
  | { id: "role"; rows: MemberView[]; role: ScopedRoleSummary }
  | { id: Exclude<MemberSectionId, "role">; rows: MemberView[]; role?: undefined };

/**
 * How an experience groups its members: by presence (online, offline), or,
 * in Night Transit's Peers panel, by path (direct, through a relay, online
 * without a live session, offline).
 */
export type MemberGrouping = "presence" | "path";

/**
 * How each concept draws the panel beside `#chat` (the mockups win): a
 * Members panel grouped by presence (Open Sky's floating "Here now" card,
 * Aperture's aside, Horizon's glass presence panel, Pixel City's shelf), or
 * a Peers panel with the pack's link map (Night Transit grouped by path,
 * Relay by presence); the header's one action; and the foot each mockup
 * ends with.
 */
export interface MembersDialect {
  kind: "members" | "peers";
  grouping: MemberGrouping;
  /** Open Sky lists who is here and keeps the rest behind "Show all". */
  collapsible: boolean;
  action: "invite" | "find" | "close" | "none";
  foot: "offline" | "facts" | "mesh" | "shelf" | "service" | "none";
}

export const MEMBER_DIALECTS: Record<ExperienceId, MembersDialect> = {
  sky: { kind: "members", grouping: "presence", collapsible: true, action: "invite", foot: "offline" },
  lens: { kind: "members", grouping: "presence", collapsible: false, action: "find", foot: "facts" },
  horizon: { kind: "members", grouping: "presence", collapsible: false, action: "invite", foot: "mesh" },
  pixel: { kind: "members", grouping: "presence", collapsible: false, action: "close", foot: "shelf" },
  night: { kind: "peers", grouping: "path", collapsible: false, action: "close", foot: "service" },
  relay: { kind: "peers", grouping: "presence", collapsible: false, action: "none", foot: "none" },
  terminal: { kind: "members", grouping: "presence",
    collapsible: false, action: "close", foot: "none" },
};

/** Owner first, then Admins, then members holding a role, then the rest. */
function standingRank(view: MemberView): number {
  if (view.isOwner) return 0;
  if (view.isAdmin) return 1;
  return view.roles.length > 0 ? 2 : 3;
}

const collators = new Map<string, Intl.Collator>();

/** One collator per locale for the session: building one is slower than a whole sort of names. */
function nameCollator(locale: string): Intl.Collator {
  let collator = collators.get(locale);
  if (collator === undefined) {
    collator = new Intl.Collator(locale, { sensitivity: "base" });
    collators.set(locale, collator);
  }
  return collator;
}

function byName(collator: Intl.Collator) {
  return (a: MemberView, b: MemberView) =>
    collator.compare(a.name, b.name) || (a.accountId < b.accountId ? -1 : a.accountId > b.accountId ? 1 : 0);
}

/**
 * The panel's groups, in order, without empty ones (pure). Online members
 * sort by standing, then name; offline ones by who was seen last (hidden and
 * never-seen ones after), then name. `locale` orders names as the reader
 * reads them.
 *
 * A hoisted role in `roles` (the Space's role list, top role first) gets a
 * group of its own above the rest, as on Discord: its online members, each
 * in the first hoisted role they hold, and nobody twice. The groups of the
 * hoisted roles come in role order; an offline member of one stays among the
 * offline, and before presence answers the one `all` group makes no claim
 * about who is here, so it makes none about a role's members either.
 */
export function memberSections(
  views: readonly MemberView[],
  grouping: MemberGrouping,
  locale: string,
  roles: readonly ScopedRoleSummary[],
): MemberSection[] {
  const named = byName(nameCollator(locale));
  const byStanding = (a: MemberView, b: MemberView) => standingRank(a) - standingRank(b) || named(a, b);
  const bySeen = (a: MemberView, b: MemberView) =>
    (b.lastSeenMs ?? -1) - (a.lastSeenMs ?? -1) || named(a, b);
  if (views.every((view) => view.presence === "unknown")) {
    return views.length === 0 ? [] : [{ id: "all", rows: [...views].sort(byStanding) }];
  }
  const everyoneOnline = views.filter((view) => view.presence === "online").sort(byStanding);
  const offline = views.filter((view) => view.presence !== "online").sort(bySeen);
  const roleSections = roles
    .filter((role) => role.hoist)
    .map(
      (role): MemberSection => ({
        id: "role",
        role,
        rows: everyoneOnline.filter((view) => view.look.hoistRoleId === role.roleId),
      }),
    );
  const placed = new Set(roleSections.flatMap((section) => section.rows));
  const online = everyoneOnline.filter((view) => !placed.has(view));
  const sections: MemberSection[] = [
    ...roleSections,
    ...(grouping === "presence"
      ? [{ id: "online" as const, rows: online }]
      : [
          { id: "direct" as const, rows: online.filter((view) => view.path === "direct") },
          { id: "relayed" as const, rows: online.filter((view) => view.path === "relayed") },
          {
            id: "reachable" as const,
            rows: online.filter((view) => view.path !== "direct" && view.path !== "relayed"),
          },
        ]),
    { id: "offline", rows: offline },
  ];
  return sections.filter((section) => section.rows.length > 0);
}

/** Members whose name contains `query` (case and accent folded); every member for a blank query. */
export function filterMemberViews(views: readonly MemberView[], query: string): readonly MemberView[] {
  const needle = foldName(query.trim());
  if (needle === "") return views;
  return views.filter((view) => foldName(view.name).includes(needle));
}

/** Preserve shown-name substring matches locally, plus every indexed page, once per account. */
export function mergeMemberSearch(loaded: readonly MemberView[], indexed: readonly MemberView[], query: string): readonly MemberView[] {
  return [...new Map([...indexed, ...filterMemberViews(loaded, query)].map(view => [view.accountId, view])).values()];
}

function foldName(text: string): string {
  return text
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .toLowerCase()
    .replace(/ı/g, "i");
}

/** The counts a panel header and foot state: only what presence proved. */
export interface MemberTally {
  total: number;
  /** Members online now, the reader included; `null` until presence answers. */
  online: number | null;
  direct: number;
  relayed: number;
}

export function memberTally(views: readonly MemberView[]): MemberTally {
  const known = views.some((view) => view.presence !== "unknown");
  let online = 0;
  let direct = 0;
  let relayed = 0;
  for (const view of views) {
    if (view.presence !== "online") continue;
    online += 1;
    if (view.path === "direct") direct += 1;
    if (view.path === "relayed") relayed += 1;
  }
  return { total: views.length, online: known ? online : null, direct, relayed };
}

/**
 * Whether the Space has no company right now (pure): presence answered and no
 * member other than the reader is online. It reads the views the list shows,
 * so it can never contradict a row; the reader's own row never counts (the
 * reader's other devices are that same account, one row here), and a member
 * counts as reachable whatever its path. `false` before presence answers:
 * nothing is claimed then.
 */
export function peersPending(views: readonly MemberView[]): boolean {
  if (views.every((view) => view.presence === "unknown")) return false;
  return !views.some((view) => !view.isLocal && view.presence === "online");
}

// ---------------------------------------------------------------------------
// Geometry. Every row and group heading has a fixed height per experience
// (the mockups' own), so the windowed list places items and computes its
// FLIP offsets from indices alone, never from a layout read.

export interface MemberMetrics {
  /** A member row (the mockup's `.mem`, `.pr-row`, `.prow`, `.peer`, `.pp-row`). */
  row: number;
  /** A group heading. */
  head: number;
  /** Space above every heading but the first (the mockups' margins between groups). */
  gap: number;
  /** Avatar size, px. */
  avatar: 24 | 32;
  chips?: number;
}

/** Each concept's values: sky `.mem` 44 / `.memgroup__head` 24 + 14; lens `.mem` 46 / `.sect > h3` 30, `.sect` 10; horizon `.pr-row` 44 / `.pr-sec` 28 + 6; pixel `.prow` 44 / `.psec` 28 + 8 (every heading); night `.peer` 40 / `.pgroup` 32; relay `.pp-row` 42 / `.pp-sec` 16 + 9.5 + 6. */
export const MEMBER_METRICS: Record<ExperienceId, MemberMetrics> = {
  sky: { row: 44, head: 24, gap: 14, avatar: 32 },
  lens: { row: 46, head: 30, gap: 10, avatar: 32 },
  horizon: { row: 44, head: 28, gap: 6, avatar: 32 },
  pixel: { row: 44, head: 36, gap: 0, avatar: 24 },
  night: { row: 40, head: 32, gap: 0, avatar: 32 },
  relay: { row: 42, head: 32, gap: 0, avatar: 32 },
  terminal: { row: 60, head: 40, gap: 0, avatar: 32, chips: 0 },
};

/** A group's heading in the flat list; a `role` group's names the hoisted role. */
export type MemberHeadItem = {
  kind: "head";
  key: string;
  count: number;
  first: boolean;
} & (
  | { section: "role"; role: ScopedRoleSummary }
  | { section: Exclude<MemberSectionId, "role">; role: null }
);

export type MemberListItem =
  | MemberHeadItem
  | { kind: "row"; key: string; section: MemberSectionId; view: MemberView };

/**
 * The flat list the panel renders: each group's heading, then its rows.
 * `headings: false` drops the headings (Open Sky's "Here now" card lists
 * its one group under the card's own title).
 */
export function memberListItems(sections: readonly MemberSection[], headings = true): MemberListItem[] {
  const items: MemberListItem[] = [];
  sections.forEach((section, index) => {
    if (headings) {
      const group =
        section.id === "role"
          ? ({ key: `head:role:${section.role.roleId}`, section: section.id, role: section.role } as const)
          : ({ key: `head:${section.id}`, section: section.id, role: null } as const);
      items.push({ kind: "head", count: section.rows.length, first: index === 0, ...group });
    }
    for (const view of section.rows) {
      items.push({ kind: "row", key: `row:${view.accountId}`, section: section.id, view });
    }
  });
  return items;
}

/** One fixed chip line; shared by markup and windowed-list geometry. */
export const MEMBER_ROLE_CHIP_HEIGHT = 20;

/** One item's height. */
export function memberItemSize(item: MemberListItem, metrics: MemberMetrics): number {
  if (item.kind === "row") {
    const chips = item.view.isOwner || item.view.isAdmin || item.view.roles.length > 0;
    return metrics.row + (chips ? (metrics.chips ?? MEMBER_ROLE_CHIP_HEIGHT) : 0);
  }
  return metrics.head + (item.first ? 0 : metrics.gap);
}

/** Each item's top offset in the list, by index (pure; the FLIP offsets come from these). */
export function memberItemOffsets(items: readonly MemberListItem[], metrics: MemberMetrics): number[] {
  const offsets: number[] = [];
  let top = 0;
  for (const item of items) {
    offsets.push(top);
    top += memberItemSize(item, metrics);
  }
  return offsets;
}

/**
 * How far each row that stays in the list moved, by key (pure): the offset
 * it had before minus the one it has now. Rows that did not move, and rows
 * that are new, are left out.
 */
export function memberRowShifts(
  before: ReadonlyMap<string, number>,
  items: readonly MemberListItem[],
  offsets: readonly number[],
): Map<string, number> {
  const shifts = new Map<string, number>();
  items.forEach((item, index) => {
    const previous = before.get(item.key);
    const now = offsets[index];
    if (previous === undefined || now === undefined || previous === now) return;
    shifts.set(item.key, previous - now);
  });
  return shifts;
}

/**
 * The keys of the items that were not in the list before (pure): the rows
 * that joined and the headings that appeared, which fade in where they are
 * instead of gliding from a place they never had.
 */
export function memberNewKeys(
  before: ReadonlyMap<string, number>,
  items: readonly MemberListItem[],
): string[] {
  return items.filter((item) => !before.has(item.key)).map((item) => item.key);
}

/** The heading an index sits under: the index of the last heading at or before it, or -1. */
export function memberStickyHead(items: readonly MemberListItem[], index: number): number {
  for (let at = Math.min(index, items.length - 1); at >= 0; at -= 1) {
    if (items[at]?.kind === "head") return at;
  }
  return -1;
}

// ---------------------------------------------------------------------------
// Time.

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/**
 * "Last seen" as a relative time (pure): minutes under an hour, hours under
 * a day, days after; `now` for anything under a minute (or in the future,
 * a skewed clock).
 */
export function lastSeenAgo(
  nowMs: number,
  seenMs: number,
): { value: number; unit: "minute" | "hour" | "day" } | "now" {
  const elapsed = nowMs - seenMs;
  if (elapsed < MINUTE) return "now";
  if (elapsed < HOUR) return { value: Math.floor(elapsed / MINUTE), unit: "minute" };
  if (elapsed < DAY) return { value: Math.floor(elapsed / HOUR), unit: "hour" };
  return { value: Math.floor(elapsed / DAY), unit: "day" };
}
