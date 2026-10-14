// Fetches the data a scoped Space route selection needs (ADR 0055 plan
// slice S7b2b): a Space selection loads its channels/categories, a channel
// selection additionally loads that channel's newest message page.
// `triggerScopedRouteFetches` is a plain function (no React) so "selecting a
// channel loads its page" is testable by calling it directly against a
// store and a mocked bridge, the same way `scopedChannelMessagesQuery.ts`'s
// own tests exercise `loadScopedChannelMessages`; `useScopedRouteQuerySync`
// is the thin effect that calls it whenever the resolved space/channel id
// actually changes.

import { useEffect } from "react";
import { useStore } from "zustand";

import { loadScopedChannelMessages } from "./scopedChannelMessagesQuery";
import { fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import type { ScopedRouteSelection } from "./scopedRouteSelection";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export function triggerScopedRouteFetches(
  store: ScopedSpaceQueryStore,
  selection: ScopedRouteSelection,
): void {
  if (selection.kind === "space" || selection.kind === "channel") {
    void fetchScopedSpaceChannels(store, selection.spaceId);
  }
  if (selection.kind === "channel") {
    void loadScopedChannelMessages(store, selection.spaceId, selection.channelId);
  }
}

export function useScopedRouteQuerySync(
  store: ScopedSpaceQueryStore,
  selection: ScopedRouteSelection,
): void {
  const accountId = useStore(store, state => state.accountId);
  const spaceId =
    selection.kind === "space" || selection.kind === "channel"
      ? selection.spaceId
      : null;
  const channelId = selection.kind === "channel" ? selection.channelId : null;

  useEffect(() => {
    // Query results from before account binding are deliberately discarded. Wait for binding,
    // and retry on a binding change even when the route itself stayed on the same channel.
    if (accountId === null) return;
    triggerScopedRouteFetches(store, selection);
    // `selection` itself is not a dependency: `spaceId`/`channelId` already
    // capture every change that should trigger a new fetch, and `selection`
    // is a fresh object every render (`resolveScopedRouteSelection` is
    // called anew each time), which would otherwise refetch on every render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [store, spaceId, channelId, accountId]);
}
