// Fetch actions for the seven non-paginated scoped query-store resources
// (ADR 0055 plan slice S7b2a): the Space list, one Space's channels and
// categories, one Space's members, one Space's pending join requests, (ADR
// 0055 plan slice S36a) the local account's moderation standing in one
// Space, (ADR 0055 plan slice S36b) one Space's roles, and (ADR 0055 plan
// slice S36c) one channel's access list. Message pages are
// `scopedChannelMessagesQuery.ts`'s own concern (they paginate; these seven
// never do -- none of their backing commands takes a cursor).
//
// Each action follows the same shape: capture a request generation, write
// an in-flight marker synchronously, await the bridge call, then write the
// result only if nothing newer has since claimed the same entry key (see
// `scopedSpaceQueryRuntime.ts`'s own doc for why this is not written as one
// shared generic helper).

import { shallow } from "zustand/shallow";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { scopedChannelAccess } from "../../bridge/scopedChannelAccessBridge";
import { scopedPendingJoinRequests } from "../../bridge/scopedJoinBridge";
import { scopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import { scopedSpaceRoles } from "../../bridge/scopedRolesBridge";
import {
  scopedListSpaces,
  scopedSpaceChannels,
  SCOPED_MEMBER_PAGE_MAX,
  scopedSpaceMembersById,
  scopedSpaceMembersPage,
  type ScopedSpaceMember,
} from "../../bridge/scopedSpacesBridge";
import { marksOfMembers, publishPhotoMarks } from "../../state/photos/personPhotos";

import { liveScopedSpaces } from "./scopedDeletedSpaces";
import { patchMemberRows } from "./memberRowPatch";
import { scopedMemberOnScreen, scopedMemberPaging, setScopedMemberPaging } from "./scopedMemberPaging";
import {
  coalesceLoad,
  isLatestGeneration,
  nextRequestGeneration,
  SCOPED_SPACE_LIST_KEY,
  scopedChannelAccessKey,
  scopedChannelsKey,
  scopedJoinRequestsKey,
  scopedMembersKey,
  scopedModerationKey,
  scopedRolesKey,
} from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** The account's Spaces, without the ones their owner deleted (test round 1, T29a). */
export async function fetchScopedSpaceList(store: ScopedSpaceQueryStore): Promise<void> {
  const key = SCOPED_SPACE_LIST_KEY;
  const generation = nextRequestGeneration();
  const current = store.getState().entries[key];
  const spaces = current?.kind === "spaceList" ? current.spaces : [];
  const syncing = current?.kind === "spaceList" ? current.syncing : [];
  const directoryOverflow = current?.kind === "spaceList" ? (current.directoryOverflow ?? 0) : 0;
  store.getState().replace(key, {
    kind: "spaceList",
    status: spaces.length > 0 ? "refreshing" : "loading",
    spaces,
    syncing,
    directoryOverflow,
    requestGeneration: generation,
    errorCode: null,
  });
  try {
    const response = await scopedListSpaces();
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "spaceList",
      status: "ready",
      // A Space its owner deleted is not listed; `scopedDeletedSpaces.ts` holds it for its notice.
      spaces: liveScopedSpaces(store.getState().accountId, response.spaces),
      syncing: response.syncing,
      directoryOverflow: response.directoryOverflow ?? 0,
      requestGeneration: generation,
      errorCode: null,
    });
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "spaceList",
      status: "error",
      spaces,
      syncing,
      directoryOverflow,
      requestGeneration: generation,
      errorCode: commandErrorCode(error),
    });
  }
}

/**
 * The Space's channels and categories. Coalesced (MC3 finding F1-a): every
 * message refetches this list for its unread counts, so a burst costs one
 * fetch in flight and one trailing fetch.
 */
export function fetchScopedSpaceChannels(store: ScopedSpaceQueryStore, spaceId: string): Promise<void> {
  return coalesceLoad(store, scopedChannelsKey(spaceId), () => fetchChannelsOnce(store, spaceId));
}

async function fetchChannelsOnce(store: ScopedSpaceQueryStore, spaceId: string): Promise<void> {
  const key = scopedChannelsKey(spaceId);
  const generation = nextRequestGeneration();
  const current = store.getState().entries[key];
  const channels = current?.kind === "channels" ? current.channels : [];
  const categories = current?.kind === "channels" ? current.categories : [];
  store.getState().replace(key, {
    kind: "channels",
    spaceId,
    status: channels.length > 0 ? "refreshing" : "loading",
    channels,
    categories,
    requestGeneration: generation,
    errorCode: null,
  });
  try {
    const response = await scopedSpaceChannels(spaceId);
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "channels",
      spaceId,
      status: "ready",
      // Navigation revalidates a prefetched list. Keep reader identities
      // when the bridge returned the same ordered rows. Nested changes
      // (including a new cover object) conservatively take the new data.
      channels: channels.length === response.channels.length &&
        channels.every((channel, i) => shallow(channel, response.channels[i])) ? channels : response.channels,
      categories: categories.length === response.categories.length &&
        categories.every((category, i) => shallow(category, response.categories[i])) ? categories : response.categories,
      requestGeneration: generation,
      errorCode: null,
    });
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "channels",
      spaceId,
      status: "error",
      channels,
      categories,
      requestGeneration: generation,
      errorCode: commandErrorCode(error),
    });
  }
}

/** Members asked for at once: the bridge's most (`SCOPED_MEMBER_PAGE_MAX`). */
const MEMBER_PAGE = 500;

/**
 * What a Space's member list still has to read: all of it again, or only some rows (G7-01).
 * `afterPage` holds the accounts whose card changed while a next page was loading: that page may
 * have read their old card, so they are read again once it is in.
 */
interface MemberWork {
  full: boolean;
  accounts: Set<string>;
  afterPage: Set<string>;
}

const memberWork = new WeakMap<ScopedSpaceQueryStore, Map<string, MemberWork>>();
const loadingMoreMembers = new Set<string>();

function memberWorkOf(store: ScopedSpaceQueryStore, spaceId: string): MemberWork {
  let perStore = memberWork.get(store);
  if (perStore === undefined) {
    perStore = new Map();
    memberWork.set(store, perStore);
  }
  let work = perStore.get(spaceId);
  if (work === undefined) {
    work = { full: false, accounts: new Set(), afterPage: new Set() };
    perStore.set(spaceId, work);
  }
  return work;
}

/**
 * One run of the member list's work, coalesced on its key: a full reload when one was asked (it
 * reads every changed row too), else the rows asked. The two never run at once, so a reload never
 * overwrites a newer row, and a burst costs one load in flight and one after it.
 */
async function runMemberWork(store: ScopedSpaceQueryStore, spaceId: string): Promise<void> {
  const work = memberWorkOf(store, spaceId);
  if (work.full) {
    work.full = false;
    work.accounts.clear();
    await fetchMembersOnce(store, spaceId);
    return;
  }
  if (work.accounts.size === 0) return;
  const accounts = [...work.accounts];
  work.accounts.clear();
  await patchMembersOnce(store, spaceId, accounts);
}

/**
 * The Space's members, page by page (P-PRESENCE-SCALE section 3): the first page, and again as many
 * pages as were loaded before, so a refresh keeps the rows the list showed. Coalesced with the
 * row patches (`refreshScopedSpaceMemberRows`).
 */
export function fetchScopedSpaceMembers(store: ScopedSpaceQueryStore, spaceId: string): Promise<void> {
  memberWorkOf(store, spaceId).full = true;
  return coalesceLoad(store, scopedMembersKey(spaceId), () => runMemberWork(store, spaceId));
}

/**
 * G7-01: re-reads the rows of `accountIds` the member list holds, whose cards changed, and patches
 * them in place: no page is read again and no role recounted. Rows not loaded yet read fresh when
 * their page loads; with nothing cached there is nothing to patch.
 */
export function refreshScopedSpaceMemberRows(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  accountIds: readonly string[],
): Promise<void> {
  const entry = store.getState().entries[scopedMembersKey(spaceId)];
  if (entry?.kind !== "members" || accountIds.length === 0) return Promise.resolve();
  const work = memberWorkOf(store, spaceId);
  for (const accountId of accountIds) {
    work.accounts.add(accountId);
    if (loadingMoreMembers.has(spaceId)) work.afterPage.add(accountId);
  }
  return coalesceLoad(store, scopedMembersKey(spaceId), () => runMemberWork(store, spaceId));
}

async function patchMembersOnce(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  accountIds: readonly string[],
): Promise<void> {
  const key = scopedMembersKey(spaceId);
  const before = store.getState().entries[key];
  if (before?.kind !== "members") return;
  const loaded = new Set(before.members.map((member) => member.accountId));
  const wanted = accountIds.filter((accountId) => loaded.has(accountId));
  if (wanted.length === 0) return;
  // More rows than one read takes: the list reads again whole, which reads them all.
  if (wanted.length > SCOPED_MEMBER_PAGE_MAX) {
    await fetchMembersOnce(store, spaceId);
    return;
  }
  let rows: ScopedSpaceMember[];
  try {
    rows = await scopedSpaceMembersById(spaceId, wanted);
  } catch {
    // The next change of these cards, or the next reload, reads them again.
    return;
  }
  const current = store.getState().entries[key];
  if (current?.kind !== "members" || current.requestGeneration !== before.requestGeneration) return;
  const patched = patchMemberRows(current.members, rows);
  if (patched === current.members) return;
  publishPhotoMarks(marksOfMembers(spaceId, rows));
  store.getState().replace(key, { ...current, members: patched });
}

async function fetchMembersOnce(store: ScopedSpaceQueryStore, spaceId: string): Promise<void> {
  const key = scopedMembersKey(spaceId);
  const generation = nextRequestGeneration();
  const current = store.getState().entries[key];
  const members = current?.kind === "members" ? current.members : [];
  // F4 follow-up: read the first page and, when the reader scrolled further, every page up to
  // the one holding the row on screen; the tail after it goes back to "load on scroll".
  const anchor = scopedMemberOnScreen(spaceId);
  const anchorIndex = anchor === null ? -1 : members.findIndex((member) => member.accountId === anchor);
  const pagesWanted = anchorIndex < 0 ? 1 : Math.floor(anchorIndex / MEMBER_PAGE) + 1;
  store.getState().replace(key, {
    kind: "members",
    spaceId,
    status: members.length > 0 ? "refreshing" : "loading",
    members,
    requestGeneration: generation,
    errorCode: null,
  });
  try {
    const loaded: ScopedSpaceMember[] = [];
    let after: string | null = null;
    let pages = 0;
    let total = 0;
    let bots = 0;
    do {
      const page = await scopedSpaceMembersPage(spaceId, after, MEMBER_PAGE);
      if (!isLatestGeneration(store, key, generation)) return;
      loaded.push(...page.members);
      after = page.next;
      total = page.total;
      bots = page.bots;
      pages += 1;
    } while (after !== null && pages < pagesWanted);
    // Every avatar of these people learns whether, and at which revision, a photo is held.
    publishPhotoMarks(marksOfMembers(spaceId, loaded));
    setScopedMemberPaging(spaceId, { next: after, total, bots });
    store.getState().replace(key, {
      kind: "members",
      spaceId,
      status: "ready",
      members: loaded,
      requestGeneration: generation,
      errorCode: null,
    });
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "members",
      spaceId,
      status: "error",
      members,
      requestGeneration: generation,
      errorCode: commandErrorCode(error),
    });
  }
}

/** Appends the Space's next page of members, when one remains and none is loading already. */
export async function loadMoreScopedSpaceMembers(
  store: ScopedSpaceQueryStore,
  spaceId: string,
): Promise<void> {
  const after = scopedMemberPaging.getState().pages[spaceId]?.next ?? null;
  if (after === null || loadingMoreMembers.has(spaceId)) return;
  loadingMoreMembers.add(spaceId);
  const key = scopedMembersKey(spaceId);
  const before = store.getState().entries[key];
  try {
    const page = await scopedSpaceMembersPage(spaceId, after, MEMBER_PAGE);
    const current = store.getState().entries[key];
    // A refresh or another account's store took the entry meanwhile: its own load decides. A row
    // patch keeps the entry's generation and its rows, so the page still appends.
    if (
      before?.kind !== "members" ||
      current?.kind !== "members" ||
      current.requestGeneration !== before.requestGeneration ||
      current.status !== "ready"
    ) {
      return;
    }
    const known = new Set(current.members.map((member) => member.accountId));
    const fresh = page.members.filter((member) => !known.has(member.accountId));
    publishPhotoMarks(marksOfMembers(spaceId, fresh));
    setScopedMemberPaging(spaceId, { next: page.next, total: page.total, bots: page.bots });
    store.getState().replace(key, { ...current, members: [...current.members, ...fresh] });
  } catch {
    // The next time the last rows come on screen asks again.
  } finally {
    loadingMoreMembers.delete(spaceId);
    // The cards that changed while the page loaded patch its rows now they are in.
    const work = memberWorkOf(store, spaceId);
    if (work.afterPage.size > 0) {
      const accounts = [...work.afterPage];
      work.afterPage.clear();
      void refreshScopedSpaceMemberRows(store, spaceId, accounts);
    }
  }
}

export async function fetchScopedJoinRequests(
  store: ScopedSpaceQueryStore,
  spaceId: string,
): Promise<void> {
  const key = scopedJoinRequestsKey(spaceId);
  const generation = nextRequestGeneration();
  const current = store.getState().entries[key];
  const requests = current?.kind === "joinRequests" ? current.requests : [];
  const refusedCount = current?.kind === "joinRequests" ? current.refusedCount : 0;
  const lastRefusedAtMs = current?.kind === "joinRequests" ? current.lastRefusedAtMs : null;
  store.getState().replace(key, {
    kind: "joinRequests",
    spaceId,
    status: requests.length > 0 ? "refreshing" : "loading",
    requests,
    refusedCount,
    lastRefusedAtMs,
    requestGeneration: generation,
    errorCode: null,
  });
  try {
    const response = await scopedPendingJoinRequests(spaceId);
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "joinRequests",
      spaceId,
      status: "ready",
      requests: response.requests,
      refusedCount: response.refusedCount,
      lastRefusedAtMs: response.lastRefusedAtMs,
      requestGeneration: generation,
      errorCode: null,
    });
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "joinRequests",
      spaceId,
      status: "error",
      requests,
      refusedCount,
      lastRefusedAtMs,
      requestGeneration: generation,
      errorCode: commandErrorCode(error),
    });
  }
}

export async function fetchScopedSpaceModeration(
  store: ScopedSpaceQueryStore,
  spaceId: string,
): Promise<void> {
  const key = scopedModerationKey(spaceId);
  const generation = nextRequestGeneration();
  const current = store.getState().entries[key];
  const moderation = current?.kind === "moderation" ? current.moderation : null;
  store.getState().replace(key, {
    kind: "moderation",
    spaceId,
    status: moderation !== null ? "refreshing" : "loading",
    moderation,
    requestGeneration: generation,
    errorCode: null,
  });
  try {
    const response = await scopedSpaceModeration(spaceId);
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "moderation",
      spaceId,
      status: "ready",
      moderation: response,
      requestGeneration: generation,
      errorCode: null,
    });
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "moderation",
      spaceId,
      status: "error",
      moderation,
      requestGeneration: generation,
      errorCode: commandErrorCode(error),
    });
  }
}

export async function fetchScopedSpaceRoles(
  store: ScopedSpaceQueryStore,
  spaceId: string,
): Promise<void> {
  const key = scopedRolesKey(spaceId);
  const generation = nextRequestGeneration();
  const current = store.getState().entries[key];
  const roles = current?.kind === "roles" ? current.roles : [];
  const offers = current?.kind === "roles" ? current.offers : [];
  store.getState().replace(key, {
    kind: "roles",
    spaceId,
    status: roles.length > 0 || offers.length > 0 ? "refreshing" : "loading",
    roles,
    offers,
    requestGeneration: generation,
    errorCode: null,
  });
  try {
    const response = await scopedSpaceRoles(spaceId);
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "roles",
      spaceId,
      status: "ready",
      roles: response.roles,
      offers: response.offers,
      requestGeneration: generation,
      errorCode: null,
    });
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "roles",
      spaceId,
      status: "error",
      roles,
      offers,
      requestGeneration: generation,
      errorCode: commandErrorCode(error),
    });
  }
}

export async function fetchScopedChannelAccess(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
): Promise<void> {
  const key = scopedChannelAccessKey(spaceId, channelId);
  const generation = nextRequestGeneration();
  const current = store.getState().entries[key];
  const grants = current?.kind === "channelAccess" ? current.grants : [];
  store.getState().replace(key, {
    kind: "channelAccess",
    spaceId,
    channelId,
    status: grants.length > 0 ? "refreshing" : "loading",
    grants,
    requestGeneration: generation,
    errorCode: null,
  });
  try {
    const response = await scopedChannelAccess(spaceId, channelId);
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "channelAccess",
      spaceId,
      channelId,
      status: "ready",
      grants: response.grants,
      requestGeneration: generation,
      errorCode: null,
    });
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "channelAccess",
      spaceId,
      channelId,
      status: "error",
      grants,
      requestGeneration: generation,
      errorCode: commandErrorCode(error),
    });
  }
}
