// The online presence of the Spaces on screen (plan slice S44f), and the
// facts a Space header draws from it. A Space's presence is fetched when the
// first view watches it and again on each of its `spacePresence`
// invalidations (at most once a second per Space) and when this device's
// sharing choice changed (`refreshWatchedSpacePresence`); every view of the same
// Space shares one copy, and the last view to stop watching drops it. One
// `app-state-changed` listener serves every watched Space, and goes when none
// is watched. A failed fetch keeps the last known presence (`null` before the
// first answer): the header then shows no online count rather than a guess.
// The local account's own row is this device's knowledge, never a peer's:
// online while this device runs and shares its status, whatever its network is
// doing (a network that restarts must not flip the header's count), so a lone
// member counts itself (`withLocalPresence`).

import { useEffect, useMemo, useSyncExternalStore } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";

import { scopedSpacePresence, type ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";
import type { ScopedSyncingState } from "../../bridge/scopedSpacesBridge";
import { listenForInvalidations, type AppInvalidatedEvent } from "../../bridge/stateEvents";
import { SCOPED_SPACE_LIST_KEY, scopedMembersKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { useScopedMemberPaging } from "../../features/scopedSpaces/scopedMemberPaging";
import { useScopedSpaceQuery } from "../../features/scopedSpaces/scopedSpaceQueryStore";

interface Watch {
  accountId: string;
  spaceId: string;
  views: number;
  presence: ScopedSpacePresence | null;
  /** Bumped per fetch, so only the newest answer lands. */
  generation: number;
}

const watches = new Map<string, Watch>();
const subscribers = new Set<() => void>();
let unlisten: Promise<UnlistenFn> | null = null;

function watchKey(accountId: string, spaceId: string): string {
  return `${accountId}\n${spaceId}`;
}

function notify(): void {
  for (const subscriber of subscribers) subscriber();
}

function refresh(watch: Watch): void {
  const generation = ++watch.generation;
  void scopedSpacePresence(watch.spaceId).then(
    (presence) => {
      if (watches.get(watchKey(watch.accountId, watch.spaceId)) !== watch) return;
      if (watch.generation !== generation) return;
      watch.presence = presence;
      notify();
    },
    () => undefined,
  );
}

function onInvalidated(event: AppInvalidatedEvent): void {
  for (const watch of watches.values()) {
    if (watch.accountId !== event.accountId) continue;
    const touched =
      event.full ||
      event.scopes.some((scope) => scope.kind === "spacePresence" && scope.spaceId === watch.spaceId);
    if (touched) refresh(watch);
  }
}

/**
 * Fetches every watched Space's presence again. This device's own row follows its sharing
 * choice, and turning sharing off (or on) with no network running publishes no `spacePresence`
 * change for a watch to hear.
 */
export function refreshWatchedSpacePresence(): void {
  for (const watch of watches.values()) refresh(watch);
}

/** Starts watching one Space's presence; the returned function stops it. */
export function watchSpacePresence(accountId: string, spaceId: string): () => void {
  const key = watchKey(accountId, spaceId);
  let watch = watches.get(key);
  if (watch === undefined) {
    watch = { accountId, spaceId, views: 0, presence: null, generation: 0 };
    watches.set(key, watch);
    refresh(watch);
  }
  watch.views += 1;
  if (unlisten === null) {
    unlisten = listenForInvalidations(onInvalidated);
    // Without the event channel (a test, a preview) presence is fetched once per watch.
    void unlisten.catch(() => undefined);
  }
  const held = watch;
  return () => {
    held.views -= 1;
    if (held.views > 0) return;
    watches.delete(key);
    notify();
    if (watches.size === 0 && unlisten !== null) {
      void unlisten.then((stop) => stop(), () => undefined);
      unlisten = null;
    }
  };
}

function subscribe(subscriber: () => void): () => void {
  subscribers.add(subscriber);
  return () => subscribers.delete(subscriber);
}

/**
 * The presence with the local account's row as this device knows it (pure):
 * online while this device runs and shares its status, whatever its network is
 * doing and whether or not a peer has announced it back yet, and never with a
 * link to itself. The members panel reads its own row the same way
 * (`memberViews`), so the header's count and the panel's groups agree.
 */
export function withLocalPresence(
  presence: ScopedSpacePresence | null,
  localAccountId: string,
): ScopedSpacePresence | null {
  if (presence === null) return null;
  const online = presence.sharing;
  let found = false;
  const members = presence.members.map((member) => {
    if (member.accountId !== localAccountId) return member;
    found = true;
    return member.online === online && member.link === null ? member : { ...member, online, link: null };
  });
  if (!found) members.push({ accountId: localAccountId, online, lastSeenMs: null, link: null });
  return { ...presence, members };
}

/**
 * One Space's presence while the calling view is mounted, the local account's row this device's
 * own (`withLocalPresence`); `null` until the first answer, and no watch without a Space.
 */
export function useSpacePresence(accountId: string, spaceId: string | null): ScopedSpacePresence | null {
  useEffect(
    () => (spaceId === null ? undefined : watchSpacePresence(accountId, spaceId)),
    [accountId, spaceId],
  );
  const presence = useSyncExternalStore(
    subscribe,
    () => (spaceId === null ? null : watches.get(watchKey(accountId, spaceId))?.presence ?? null),
    () => null,
  );
  return useMemo(
    () => (spaceId === null ? null : withLocalPresence(presence, accountId)),
    [accountId, presence, spaceId],
  );
}

/** Live sessions this device holds with online members, by path (only what the backend reports). */
export interface SpacePeerFacts {
  direct: number;
  relayed: number;
  /** Sessions whose path the backend could not tell. */
  unknown: number;
}

/**
 * What a Space header may state about its Space: only what the app can
 * prove. No last-sync time is among them: no DTO reports one.
 */
export interface SpaceHeaderFacts {
  /**
   * How this device is getting on with a Space it holds nothing of yet (the
   * Space list's syncing entry, ADR 0055 decision 63); `null` once it is here.
   */
  syncing: ScopedSyncingState | null;
  /** Members of the Space, the local account included; `null` while the member list is not loaded. */
  members: number | null;
  /** Members online now (presence); `null` until the Space's presence is known. */
  online: number | null;
  /** This device's live sessions in the Space; `null` until the Space's presence is known. */
  peers: SpacePeerFacts | null;
}

/** The header facts from the syncing state, a member count and a presence answer (pure). */
export function spaceHeaderFacts(
  syncing: ScopedSyncingState | null,
  members: number | null,
  presence: ScopedSpacePresence | null,
): SpaceHeaderFacts {
  if (presence === null) return { syncing, members, online: null, peers: null };
  const peers: SpacePeerFacts = { direct: 0, relayed: 0, unknown: 0 };
  let online = 0;
  for (const member of presence.members) {
    if (!member.online) continue;
    online += 1;
    if (member.link !== null) peers[member.link.path] += 1;
  }
  return { syncing, members, online, peers };
}

/** The header facts of one Space, watching its presence while mounted. */
export function useSpaceHeaderFacts(accountId: string, spaceId: string): SpaceHeaderFacts {
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const entry = list?.kind === "spaceList" ? list.syncing.find((space) => space.spaceId === spaceId) : undefined;
  const syncing = entry?.state ?? null;
  const roster = useScopedSpaceQuery(accountId, scopedMembersKey(spaceId));
  const paging = useScopedMemberPaging(spaceId);
  const members = roster?.kind === "members" && roster.status !== "loading"
    ? paging?.total ?? roster.members.length : null;
  const presence = useSpacePresence(accountId, spaceId);
  return useMemo(() => spaceHeaderFacts(syncing, members, presence), [syncing, members, presence]);
}
