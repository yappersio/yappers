// How far each Space's member list has loaded (P-PRESENCE-SCALE section 3): the bridge pages a
// Space's members by account (`scopedSpaceMembersPage`), and the member list loads the next page as
// its last rows come on screen. `total` counts every member, loaded or not; the notification level
// defaults on it (`app/notifications/notificationLevels.ts`).

import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

export interface ScopedMemberPaging {
  /** The cursor of the next page; `null` once every member is loaded. */
  next: string | null;
  /** How many members the Space has. */
  total: number;
  /** How many of them declare themselves automated (bots). */
  bots: number;
}

interface ScopedMemberPagingState {
  pages: Readonly<Record<string, ScopedMemberPaging>>;
}

export const scopedMemberPaging = createStore<ScopedMemberPagingState>(() => ({ pages: {} }));

/**
 * The first member row each Space's list showed, kept outside the store: a refetch reads up to
 * the page holding it, so the row the reader is looking at stays on screen (F4 follow-up).
 */
const onScreen = new Map<string, string>();

export function rememberScopedMemberOnScreen(spaceId: string, accountId: string | null): void {
  if (accountId === null) onScreen.delete(spaceId);
  else onScreen.set(spaceId, accountId);
}

export function scopedMemberOnScreen(spaceId: string): string | null {
  return onScreen.get(spaceId) ?? null;
}

export function setScopedMemberPaging(spaceId: string, paging: ScopedMemberPaging): void {
  const current = scopedMemberPaging.getState().pages[spaceId];
  if (current?.next === paging.next && current.total === paging.total && current.bots === paging.bots) return;
  scopedMemberPaging.setState((state) => ({ pages: { ...state.pages, [spaceId]: paging } }));
}

/** Forgets every Space's paging: another account's Spaces are not these. */
export function resetScopedMemberPaging(): void {
  onScreen.clear();
  scopedMemberPaging.setState({ pages: {} });
}

export function useScopedMemberPaging(spaceId: string): ScopedMemberPaging | null {
  return useStore(scopedMemberPaging, (state) => state.pages[spaceId] ?? null);
}
