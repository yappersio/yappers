import { canonicalStore } from "../../../state/canonical/canonicalStore";
import { groupDataSnapshot } from "../../groups/groupData";
import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";
import type { WorkspaceSource } from "../model/types";
import { scopedSourceIds, sourceAvailability } from "./sourceModel";

/** Recheck live account and source access after an asynchronous search/attachment jump. */
export function workspaceSourceCurrent(accountId: string, source: WorkspaceSource): boolean {
  const load = canonicalStore.getState().loadState;
  if (load.kind !== "ready" || load.snapshot.account.state !== "ready" || load.snapshot.account.accountId !== accountId) return false;
  const account = load.snapshot.account;
  const ids = scopedSourceIds(source);
  if (ids === null) return sourceAvailability(source, { contacts: account.contacts }) === "ready";
  const state = scopedSpaceQueryStore.getState();
  if (state.accountId !== accountId) return false;
  const list = state.entries[SCOPED_SPACE_LIST_KEY], channels = state.entries[scopedChannelsKey(ids.spaceId)], groups = groupDataSnapshot();
  return sourceAvailability(source, {
    contacts: account.contacts,
    spaces: list?.kind === "spaceList" ? list.spaces : undefined,
    channels: channels?.kind === "channels" ? channels.channels : undefined,
    groups: groups.accountId === accountId && !groups.loading ? groups.groups : undefined,
  }) === "ready";
}
