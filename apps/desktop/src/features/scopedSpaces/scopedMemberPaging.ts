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
}

interface ScopedMemberPagingState {
  pages: Readonly<Record<string, ScopedMemberPaging>>;
}

export const scopedMemberPaging = createStore<ScopedMemberPagingState>(() => ({ pages: {} }));

export function setScopedMemberPaging(spaceId: string, paging: ScopedMemberPaging): void {
  const current = scopedMemberPaging.getState().pages[spaceId];
  if (current?.next === paging.next && current.total === paging.total) return;
  scopedMemberPaging.setState((state) => ({ pages: { ...state.pages, [spaceId]: paging } }));
}

/** Forgets every Space's paging: another account's Spaces are not these. */
export function resetScopedMemberPaging(): void {
  scopedMemberPaging.setState({ pages: {} });
}

export function useScopedMemberPaging(spaceId: string): ScopedMemberPaging | null {
  return useStore(scopedMemberPaging, (state) => state.pages[spaceId] ?? null);
}
