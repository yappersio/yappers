import { useCallback, useEffect, useMemo, useState } from "react";
import { scopedSearchSpaceMembers } from "../../bridge/scopedSpacesBridge";
import { toast } from "../../shared/ui/overlay/toast";
import { MemberSearch, type MemberSearchState } from "./memberSearch";

export function useMemberSearch(accountId: string, spaceId: string, query: string, failure: string) {
  const needle = query.trim();
  const [found, setFound] = useState<{ accountId: string; value: MemberSearchState } | null>(null);
  const search = useMemo(() => new MemberSearch(spaceId, scopedSearchSpaceMembers,
    value => setFound({ accountId, value })), [accountId, spaceId]);
  useEffect(() => { search.start(needle); return () => search.stop(); }, [search, needle]);
  const state = found?.accountId === accountId && found.value.spaceId === spaceId && found.value.query === needle ? found.value : null;
  useEffect(() => {
    if (state?.status === "error") toast.show({ tone: "danger", title: failure,
      dedupeKey: `member-search:${spaceId}` });
  }, [state, failure, spaceId, search]);
  const more = useCallback(() => search.more(), [search]);
  return { members: state?.members ?? [], loading: state === null || state.status === "loading",
    complete: state?.status === "ready" && state.next === null,
    more, hasMore: state?.next != null || state?.status === "error" };
}
