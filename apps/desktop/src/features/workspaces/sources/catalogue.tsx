import { useCallback, useEffect, useMemo } from "react";
import { useStore } from "zustand";
import { useI18n } from "../../../i18n/I18nProvider";
import { streamers, peerKey } from "../../screenShare/streamersStore";
import type { ContactSnapshot } from "../../../bridge/backend";
import { shortId } from "../../../shared/format/shortId";
import { useGroups } from "../../groups/groupData";
import { useGroupLabel } from "../../groups/groupMembers";
import { fetchScopedSpaceChannels, fetchScopedSpaceList } from "../../scopedSpaces/scopedSpaceQueries";
import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { sharerName } from "./sharerName";
import { useCanonicalStore } from "../../../state/canonical/canonicalStore";
import { scopedSpaceQueryStore, useScopedSpaceQueries, useScopedSpaceQuery } from "../../scopedSpaces/scopedSpaceQueryStore";
import type { WorkspaceSource } from "../model/types";

export interface WorkspaceSourceOption { source: WorkspaceSource; title: string; subtitle?: string; kind: WorkspaceSource["kind"] }
export function useWorkspaceCatalogue(accountId: string, contacts: readonly ContactSnapshot[]) {
  const { messages } = useI18n();
  const localName = useCanonicalStore(state => state.loadState.kind === "ready" &&
    state.loadState.snapshot.account.state === "ready"
    ? state.loadState.snapshot.account.profile?.displayName ?? null : null);
  const streams = useStore(streamers.store, state => state.entries);
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const groups = useGroups(accountId), groupName = useGroupLabel();
  useEffect(() => {
    if (scopedSpaceQueryStore.getState().accountId === accountId && scopedSpaceQueryStore.getState().entries[SCOPED_SPACE_LIST_KEY] === undefined) void fetchScopedSpaceList(scopedSpaceQueryStore);
  }, [accountId]);
  const spaces = useMemo(() => list?.kind === "spaceList" ? list.spaces.filter(space => !space.archived && (space.isMember || space.isOwner)) : [], [list]);
  const entries = useScopedSpaceQueries(accountId, spaces.map(space => scopedChannelsKey(space.spaceId)));
  const loadSpace = useCallback((spaceId: string) => { if (spaces.some(space => space.spaceId === spaceId)) void fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId); }, [spaces]);
  const items = useMemo<WorkspaceSourceOption[]>(() => [
    ...contacts.filter(contact => contact.state === "accepted").map(contact => ({ source: { kind: "dm" as const, peerId: contact.accountId }, kind: "dm" as const, title: contact.profile?.displayName ?? shortId(contact.accountId) })),
    ...groups.groups.filter(group => !group.archived && !group.syncing).map(group => ({ source: { kind: "group" as const, groupId: group.groupId, channelId: group.textChannelId }, kind: "group" as const, title: groupName(group) })),
    // A whole Space first (`WorkspaceSpaceContent`), then its rooms once its channels are read.
    ...spaces.flatMap((space, index) => { const entry = entries[index]; return [{ source: { kind: "space" as const, spaceId: space.spaceId }, kind: "space" as const, title: space.name, subtitle: messages.workspaces.wholeSpace }, ...(entry?.kind === "channels" ? entry.channels.map(channel => ({ source: { kind: channel.channelType === "voice" ? "voice" as const : "channel" as const, spaceId: space.spaceId, channelId: channel.channelId }, kind: channel.channelType === "voice" ? "voice" as const : "channel" as const, title: channel.name, subtitle: space.name })) : [])]; }),
  ], [contacts, groups.groups, groupName, spaces, entries, messages]);
  const options = useMemo<WorkspaceSourceOption[]>(() => items.flatMap(item => {
    if (item.source.kind === "dm" || item.source.kind === "group" || item.source.kind === "channel") {
      const conversation = item.source;
      const files: WorkspaceSourceOption = { source: { kind: "files", source: conversation }, kind: "files", title: `${messages.workspaces.files} · ${item.title}`, subtitle: item.subtitle };
      return conversation.kind === "dm" ? [item, files] : [item, { source: { kind: "pins", source: conversation }, kind: "pins", title: `${messages.workspaces.pinsLabel} · ${item.title}`, subtitle: item.subtitle }, files];
    }
    if (item.source.kind === "voice") {
      const voice = item.source;
      const live = streams[`${voice.spaceId}:${voice.channelId}`]?.streamers ?? [];
      const local = { accountId, name: localName, youLabel: messages.scopedSpaces.authorYou };
      const shares: WorkspaceSourceOption[] = live.map(peer => ({ source: { kind: "share", spaceId: voice.spaceId, channelId: voice.channelId, streamId: peerKey(peer) }, kind: "share", title: `${messages.screenShare.screen} · ${sharerName(peer.accountId, voice, local, contacts)}`, subtitle: item.title }));
      return [item, ...shares];
    }
    return [item];
  }), [items, streams, contacts, accountId, localName, messages]);
  const spaceRows = useMemo(() => spaces.map((space, i) => ({ id: space.spaceId, name: space.name, loaded: entries[i]?.kind === "channels" })), [spaces, entries]);
  return { items: options, loading: list === null || list.status === "loading" || groups.loading, spaces: spaceRows, loadSpace };
}
