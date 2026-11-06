import { useEffect, useMemo } from "react";
import { useCanonicalStore } from "../../../state/canonical/canonicalStore";
import { useGroups } from "../../groups/groupData";
import { useGroupLabel } from "../../groups/groupMembers";
import { fetchScopedChannelPermissions } from "../../scopedSpaces/scopedChannelPermissionsQuery";
import { scopedChannelCapabilities } from "../../scopedSpaces/scopedChannelPermissionsModel";
import { fetchScopedSpaceChannels, fetchScopedSpaceList } from "../../scopedSpaces/scopedSpaceQueries";
import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey, scopedMembersKey, scopedRolesKey, scopedChannelPermissionsKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "../../scopedSpaces/scopedSpaceQueryStore";
import { usableScopedPermissions } from "../../scopedSpaces/scopedSpaceCapabilities";
import type { WorkspaceSource } from "../model/types";
import { scopedSourceIds, underlyingSource } from "./sourceModel";

/** Metadata only: no full page shell, roster fetch or on-screen singleton ownership. */
export function useWorkspaceScopedData(accountId: string, source: WorkspaceSource) {
  const target = underlyingSource(source);
  const ids = scopedSourceIds(source) ?? { spaceId: "", channelId: "" };
  const { spaceId, channelId } = ids;
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const channels = useScopedSpaceQuery(accountId, scopedChannelsKey(spaceId));
  const members = useScopedSpaceQuery(accountId, scopedMembersKey(spaceId));
  const roles = useScopedSpaceQuery(accountId, scopedRolesKey(spaceId));
  const channelPermissions = useScopedSpaceQuery(accountId, scopedChannelPermissionsKey(spaceId, channelId));
  const groups = useGroups(accountId), label = useGroupLabel();
  const group = target.kind === "group" ? groups.groups.find(row => row.groupId === target.groupId) ?? null : null;
  const space = list?.kind === "spaceList" ? list.spaces.find(row => row.spaceId === spaceId) ?? null : null;
  const knownMember = target.kind === "group" ? group !== null && !group.archived && !group.syncing : space !== null && !space.archived && (space.isMember || space.isOwner);
  useEffect(() => {
    if (scopedSpaceQueryStore.getState().accountId !== accountId) return;
    if (target.kind !== "group" && scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY] === undefined) void fetchScopedSpaceList(scopedSpaceQueryStore);
  }, [accountId, target.kind]);
  useEffect(() => {
    if (!knownMember || !spaceId || !channelId) return;
    if (scopedSpaceQueryStore.getState().entries[scopedChannelsKey(spaceId)] === undefined) void fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId);
    if (target.kind !== "group" && scopedSpaceQueryStore.getState().entries[scopedChannelPermissionsKey(spaceId, channelId)] === undefined) void fetchScopedChannelPermissions(scopedSpaceQueryStore, spaceId, channelId);
  }, [accountId, spaceId, channelId, knownMember, target.kind]);
  const localName = useCanonicalStore(state => state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready" ? state.loadState.snapshot.account.profile?.displayName ?? null : null);
  const channel = channels?.kind === "channels" ? channels.channels.find(row => row.channelId === channelId) ?? null : null;
  const permissions = useMemo(() => usableScopedPermissions(space), [space]);
  const capabilities = scopedChannelCapabilities(permissions, channelPermissions?.kind === "channelPermissions" ? channelPermissions.permissions : null);
  return { ...ids, target, list, channels, members, roles, group, groups, space, channel, localName, permissions, capabilities, knownMember, name: group ? label(group) : space?.name ?? "" };
}
