import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router";
import { ListTree } from "lucide-react";
import type { ScopedChannelSummary } from "../../../bridge/scopedSpacesBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { HubButton } from "../../../shared/ui/primitive/HubButton";
import { buildSpaceChannelRoute, productLocationState } from "../../../app/router/routeDescriptors";
import { ScopedChannelSelectContext, ScopedChannelSidebar } from "../../scopedSpaces/ScopedChannelSidebar";
import { fetchScopedSpaceChannels, fetchScopedSpaceList } from "../../scopedSpaces/scopedSpaceQueries";
import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "../../scopedSpaces/scopedSpaceQueryStore";
import type { RoomSource, SpaceRoom, WorkspaceSource } from "../model/types";
import { RoomContent, SourceUnavailable, type WorkspaceSourceContentProps } from "./WorkspaceSourceContent";

type SpaceSource = Extract<WorkspaceSource, { kind: "space" }>;

/** How a room of the Space shows on the Canvas: a voice room by its voice view, any other room as a channel. */
export function spaceRoomFor(channel: Pick<ScopedChannelSummary, "channelId" | "channelType">): SpaceRoom {
  return { kind: channel.channelType === "voice" ? "voice" : "channel", channelId: channel.channelId };
}

/** The room a Space window shows before the reader picks one: the first text room of its list. */
export function defaultSpaceRoom(channels: readonly Pick<ScopedChannelSummary, "channelId" | "channelType">[]): SpaceRoom | null {
  const first = channels.find(channel => channel.channelType === "text") ?? null;
  return first === null ? null : spaceRoomFor(first);
}

/**
 * A whole Space in one Canvas window: the Space's own channel list (categories, text, voice and
 * Yapp rooms with their unread counts, as its sidebar draws them) beside the room it shows. A row
 * picks the room here rather than leaving the Canvas. In a narrow window the list folds behind a
 * Rooms button that names the room shown.
 */
export function WorkspaceSpaceContent(props: Omit<WorkspaceSourceContentProps, "source"> & { source: SpaceSource }) {
  const { messages } = useI18n();
  const text = messages.workspaces;
  const navigate = useNavigate();
  const { source, accountId, onSelectRoom } = props;
  const { spaceId } = source;
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const entry = useScopedSpaceQuery(accountId, scopedChannelsKey(spaceId));
  const space = list?.kind === "spaceList" ? list.spaces.find(row => row.spaceId === spaceId) ?? null : null;
  const member = space !== null && !space.archived && (space.isMember || space.isOwner);
  useEffect(() => {
    const store = scopedSpaceQueryStore.getState();
    if (store.accountId !== accountId) return;
    if (store.entries[SCOPED_SPACE_LIST_KEY] === undefined) void fetchScopedSpaceList(scopedSpaceQueryStore);
    if (member && store.entries[scopedChannelsKey(spaceId)] === undefined) void fetchScopedSpaceChannels(scopedSpaceQueryStore, spaceId);
  }, [accountId, spaceId, member]);
  const channels = useMemo(() => entry?.kind === "channels" ? entry.channels : [], [entry]);
  const room = source.room ?? defaultSpaceRoom(channels);
  const channel = room === null ? null : channels.find(row => row.channelId === room.channelId) ?? null;
  const treeId = useId();
  const [treeOpen, setTreeOpen] = useState(false);
  const toggle = useRef<HTMLButtonElement>(null);
  const select = useCallback((next: SpaceRoom) => { onSelectRoom?.(next); setTreeOpen(false); }, [onSelectRoom]);
  const selectChannel = useCallback((next: ScopedChannelSummary) => select(spaceRoomFor(next)), [select]);
  const openStage = useCallback((channelId: string) => select({ kind: "voice", channelId }), [select]);

  if (list?.kind !== "spaceList") return <SourceUnavailable loading />;
  if (!member) return <SourceUnavailable />;
  // The kind follows the room as the list knows it now, whatever the window last kept.
  const shown: Extract<RoomSource, { kind: "channel" | "voice" }> | null = room === null ? null
    : { kind: channel === null ? room.kind : spaceRoomFor(channel).kind, spaceId, channelId: room.channelId };
  return <div className="workspace-space" data-tree-open={treeOpen ? "" : undefined}><div className="workspace-space-layout">
    <div className="workspace-space-bar">
      <HubButton ref={toggle} size="sm" variant="ghost" icon={<ListTree size={14} aria-hidden="true" />} aria-expanded={treeOpen} aria-controls={treeId}
        onClick={() => setTreeOpen(open => !open)}>
        <span data-user-text="">{channel?.name ?? text.spaceRooms}</span>
      </HubButton>
    </div>
    <nav id={treeId} className="workspace-space-tree" aria-label={text.spaceRooms}
      onKeyDown={event => { if (treeOpen && event.key === "Escape") { event.preventDefault(); event.stopPropagation(); setTreeOpen(false); toggle.current?.focus(); } }}>
      <ScopedChannelSelectContext.Provider value={selectChannel}>
        <ScopedChannelSidebar accountId={accountId} spaceId={spaceId} entry={entry} activeChannelId={room?.channelId ?? null}
          channelSettingsChannelId={null} actions={null} onOpenStage={openStage} />
      </ScopedChannelSelectContext.Provider>
    </nav>
    <div className="workspace-space-room">
      {shown === null ? <SourceUnavailable loading={entry?.kind !== "channels"} />
        // A Yapp room or a forum shows in its Space, as when it is opened on its own (`workspaceSourceFromCommand`).
        : channel !== null && (channel.channelType === "app" || channel.channelType === "forum")
          ? <div className="workspace-source-state" role="status">{text.roomOpensInSpace}
            <HubButton size="sm" onClick={() => void navigate(buildSpaceChannelRoute(spaceId, channel.channelId), { state: productLocationState(accountId) })}>{text.openInSpace}</HubButton>
          </div>
          : <RoomContent key={`${shown.kind}:${shown.channelId}`} {...props} source={shown} />}
    </div>
  </div></div>;
}
