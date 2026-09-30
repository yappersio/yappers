// What the device knows when a notification is clicked (`openNoticeTarget.ts`), read from the
// stores the engine watches. A list counts as known once it loaded and stays known while it
// refreshes; before that, or after a load that failed, it is unknown (`null`), and the click opens
// the conversation instead of judging it gone by a list that was never read.

import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
} from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import type {
  ScopedQueryStatus,
  ScopedSpaceQueryStore,
} from "../../features/scopedSpaces/scopedSpaceQueryStore";
import type { CanonicalStore } from "../../state/canonical/canonicalStore";
import type { NoticeTargetFacts } from "./openNoticeTarget";
import { readReadyAccount } from "./readAccount";

function isLoaded(status: ScopedQueryStatus): boolean {
  return status === "ready" || status === "refreshing";
}

export function readNoticeTargetFacts(
  stores: { canonical: CanonicalStore; queryStore: ScopedSpaceQueryStore },
  accountId: string,
  locked: boolean,
): NoticeTargetFacts {
  const { entries } = stores.queryStore.getState();
  const list = entries[SCOPED_SPACE_LIST_KEY];
  return {
    locked,
    contacts: readReadyAccount(stores.canonical, accountId)?.contacts ?? [],
    spaces: list?.kind === "spaceList" && isLoaded(list.status) ? list.spaces : null,
    channelsOf(spaceId) {
      const channels = entries[scopedChannelsKey(spaceId)];
      return channels?.kind === "channels" && isLoaded(channels.status) ? channels.channels : null;
    },
  };
}
