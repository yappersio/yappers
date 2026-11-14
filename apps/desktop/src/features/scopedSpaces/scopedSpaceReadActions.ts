import { scopedMarkSpaceRead } from "../../bridge/scopedMessagesBridge";
import { fetchScopedSpaceChannels, fetchScopedSpaceList } from "./scopedSpaceQueries";
import { fetchScopedSpacesDashboard } from "./scopedSpacesDashboardQuery";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * #217: marks every accessible channel of one Space read in the backend, then refreshes the
 * channel summaries that carry the unread counts, the Space dashboard and the Space list, so
 * every surface loses the badge in the same pass. `channelIds` names the channels the backend
 * marked; `fetchScopedSpaceChannels` reads them all back in one request.
 */
export async function markScopedSpaceRead(
  store: ScopedSpaceQueryStore,
  spaceId: string,
): Promise<void> {
  await scopedMarkSpaceRead(spaceId);
  await Promise.all([
    fetchScopedSpaceChannels(store, spaceId),
    fetchScopedSpacesDashboard(store),
    fetchScopedSpaceList(store),
  ]);
}
