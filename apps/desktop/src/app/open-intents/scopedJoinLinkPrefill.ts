// Ephemeral, cross-screen prefill for the Space rail's "join with a link"
// dialog (MVP plan section 2.4: a deep link or a DM Join card opens the join
// screen with the link already filled in -- a link never joins by itself,
// the user's own Join action does). Shaped after `friendRequestPrefill.ts`'s
// own account-bound, memory-only, explicitly-cleared prefill for the
// friend-request modal, with one difference: that modal is a global Utility
// Layer modal already opened by an explicit `openModal(...)` call, so its
// own prefill only ever needs a plain, one-shot read at the moment it opens.
// `ScopedJoinWithLinkDialog` is local state owned by `ScopedSpaceRail` (see
// that dialog's own doc for why it stays outside the Utility Layer) -- there
// is no equivalent global "open" call for it to piggyback on, so this
// store's own pending value has to be what tells the rail to open its
// dialog in the first place, not only what the dialog reads once open. That
// needs a reactive read, hence the small Zustand store (the same "tiny
// store" shape `feedbackStore.ts`/`scopedSpaceQueryStore.ts` already use)
// rather than `friendRequestPrefill.ts`'s bare module variable.

import type { useNavigate } from "react-router";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";

import type { ScopedJoinHistoryChoice } from "../../bridge/scopedHistoryBridge";
import { buildProductRoute, productLocationState } from "../router/routeDescriptors";

interface ScopedJoinLinkPrefillState {
  /** `history`: the window a direct-message invitation card chose before it opened the dialog. */
  pending: {
    accountId: string;
    link: string;
    history: ScopedJoinHistoryChoice | null;
  } | null;
}

type ScopedJoinLinkPrefillStore = StoreApi<ScopedJoinLinkPrefillState>;

function createScopedJoinLinkPrefillStore(): ScopedJoinLinkPrefillStore {
  return createStore<ScopedJoinLinkPrefillState>()(() => ({ pending: null }));
}

const scopedJoinLinkPrefillStore = createScopedJoinLinkPrefillStore();

export function setScopedJoinLinkPrefill(
  accountId: string,
  link: string,
  history: ScopedJoinHistoryChoice | null = null,
): void {
  scopedJoinLinkPrefillStore.setState({ pending: { accountId, link, history } });
}

/** A plain, non-reactive read -- mirrors `friendRequestPrefill.ts`'s own `readFriendRequestPrefill` for callers (and tests) that just need the current value once. */
export function readScopedJoinLinkPrefill(accountId: string): string {
  const pending = scopedJoinLinkPrefillStore.getState().pending;
  return pending?.accountId === accountId ? pending.link : "";
}

/** The window that came with the pending link, `null` when the caller named none. */
export function readScopedJoinLinkHistory(accountId: string): ScopedJoinHistoryChoice | null {
  const pending = scopedJoinLinkPrefillStore.getState().pending;
  return pending?.accountId === accountId ? pending.history : null;
}

export function clearScopedJoinLinkPrefill(accountId?: string): void {
  const pending = scopedJoinLinkPrefillStore.getState().pending;
  if (accountId === undefined || pending?.accountId === accountId) {
    scopedJoinLinkPrefillStore.setState({ pending: null });
  }
}

/** The reactive counterpart `ScopedSpaceRail.tsx`/`ScopedJoinWithLinkDialog.tsx` actually render from: a component calling this re-renders when the pending link for `accountId` changes, which is what lets the rail notice a link prefilled after it had already mounted. */
export function useScopedJoinLinkPrefill(accountId: string): string {
  return useStore(scopedJoinLinkPrefillStore, (state) =>
    state.pending?.accountId === accountId ? state.pending.link : "",
  );
}

/**
 * The one path both the deep-link dispatcher (`OpenIntentOwners.tsx`, for
 * `yappers://spaces/join?link=...`) and the DM timeline's Join card
 * (`MessageTimeline.tsx`) use to open the join screen: prefill the link,
 * then navigate to Spaces. Neither caller redeems the link -- only the
 * user's own Join action inside the dialog does that.
 */
export function openScopedSpaceJoin(
  accountId: string,
  link: string,
  navigate: ReturnType<typeof useNavigate>,
  history: ScopedJoinHistoryChoice | null = null,
): void {
  setScopedJoinLinkPrefill(accountId, link, history);
  void navigate(buildProductRoute({ kind: "spaces" }), {
    state: productLocationState(accountId),
  });
}
