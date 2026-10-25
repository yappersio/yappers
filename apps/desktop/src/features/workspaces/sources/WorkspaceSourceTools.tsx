import { useCallback, useEffect, useMemo, useRef } from "react";
import type { AppSnapshot, ContactSnapshot } from "../../../bridge/backend";
import { useI18n } from "../../../i18n/I18nProvider";
import { DmSharedContent } from "../../messages/sharedContent/DmSharedContent";
import { ScopedSharedContent } from "../../messages/sharedContent/ScopedSharedContent";
import { ScopedPinnedPanel } from "../../scopedSpaces/ScopedPinnedPanel";
import { ScopedMemberPanel } from "../../scopedSpaces/ScopedMemberPanel";
import { fetchScopedSpaceMembers, fetchScopedSpaceRoles, fetchScopedSpaceModeration } from "../../scopedSpaces/scopedSpaceQueries";
import { scopedChannelMessagesKey, scopedModerationKey, scopedMembersKey, scopedRolesKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "../../scopedSpaces/scopedSpaceQueryStore";
import { jumpToScopedMessage, type ScopedJumpTarget } from "../../scopedSpaces/scopedSearchJump";
import { scopedMemberNames } from "../../scopedSpaces/scopedTimelineAdapter";
import type { ConversationSource, WorkspaceSource } from "../model/types";
import { sourceAvailability, underlyingSource, conversationSource } from "./sourceModel";
import { useWorkspaceScopedData } from "./useWorkspaceScopedData";
import { SourceUnavailable } from "./WorkspaceSourceContent";
import { WorkspaceProfileSummary } from "./WorkspaceProfileContext";
import { publishWorkspaceJump } from "./workspaceJumps";
import { showDmMessage, type DmShowOutcome } from "../../messages/dmJump";
import { showToolSource } from "./showToolSource";
import { workspaceSourceCurrent } from "./sourceGuard";

export function workspaceSourceCapabilities(source: WorkspaceSource) {
  const target = underlyingSource(source);
  const conversation = target.kind === "dm" || target.kind === "group" || target.kind === "channel";
  return { search: conversation, profile: target.kind === "dm", members: target.kind !== "dm", pins: target.kind === "group" || target.kind === "channel", files: conversation };
}
export interface WorkspaceSourceInspectorProps {
  source: WorkspaceSource;
  accountId: string;
  contacts: readonly ContactSnapshot[];
  onSnapshot(snapshot: AppSnapshot): void;
  kind: "members" | "pins" | "files";
  onClose(): void;
  /** Pins/Files can open/focus their real conversation before highlighting a result. */
  onOpenSource?(source: ConversationSource): boolean | void;
}
export function WorkspaceSourceInspector(props: WorkspaceSourceInspectorProps) {
  const target = underlyingSource(props.source);
  if (target.kind === "dm") return <DirectTools {...props} peerId={target.peerId} />;
  return <ScopedTools {...props} />;
}
function DirectTools({ accountId, contacts, peerId, kind, onClose, onOpenSource }: WorkspaceSourceInspectorProps & { peerId: string }) {
  const { localeTag } = useI18n();
  const generation = useRef(0);
  useEffect(() => () => { generation.current++; }, [accountId, peerId]);
  const showMessage = useCallback((deliveryId: string): Promise<DmShowOutcome> => {
    const mine = ++generation.current;
    const target = { kind: "dm", peerId } as const;
    return showToolSource<DmShowOutcome>({
      load: () => showDmMessage(accountId, peerId, deliveryId), success: "shown",
      isCurrent: () => mine === generation.current && workspaceSourceCurrent(accountId, target),
      open: () => onOpenSource === undefined ? false : onOpenSource(target),
    });
  }, [accountId, peerId, onOpenSource]);
  const contact = contacts.find(row => row.accountId === peerId);
  if (contact?.state !== "accepted") return <SourceUnavailable blocked={contact?.state === "blocked"} />;
  if (kind === "members") return <WorkspaceProfileSummary accountId={accountId} peerId={peerId} contacts={contacts} />;
  if (kind === "pins") return <p className="workspace-source-state">{localeTag.startsWith("tr") ? "Özel mesajlarda sabitlenen mesajlar henüz desteklenmiyor." : "Pinned messages are not available in direct chats."}</p>;
  return <div className="workspace-source-tool"><DmSharedContent accountId={accountId} peerAccountId={peerId} peerName={contact.profile?.displayName ?? peerId.slice(0, 8)} onBack={onClose} onShowMessage={showMessage} /></div>;
}
function ScopedTools({ source, accountId, contacts, onSnapshot, kind, onClose, onOpenSource }: WorkspaceSourceInspectorProps) {
  const { messages } = useI18n();
  const data = useWorkspaceScopedData(accountId, source);
  const { spaceId, channelId, group, space, channel, members, roles, localName } = data;
  const moderation = useScopedSpaceQuery(accountId, scopedModerationKey(spaceId));
  const entry = useScopedSpaceQuery(accountId, scopedChannelMessagesKey(spaceId, channelId));
  const availability = sourceAvailability(source, { contacts, spaces: data.list?.kind === "spaceList" ? data.list.spaces : undefined, groups: data.groups.loading ? undefined : data.groups.groups, channels: data.channels?.kind === "channels" ? data.channels.channels : undefined });
  useEffect(() => {
    if (availability !== "ready" || kind !== "members") return;
    const store = scopedSpaceQueryStore.getState();
    const release = [scopedMembersKey(spaceId), scopedRolesKey(spaceId), scopedModerationKey(spaceId)].map(key => store.retainWorkspace(accountId, key));
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId);
    if (source.kind !== "group") { void fetchScopedSpaceRoles(scopedSpaceQueryStore, spaceId); void fetchScopedSpaceModeration(scopedSpaceQueryStore, spaceId); }
    return () => release.forEach(stop => stop());
  }, [accountId, spaceId, availability, kind, source.kind]);
  const generation = useRef(0);
  useEffect(() => () => { generation.current++; }, [accountId, spaceId, channelId]);
  const jump = useCallback(async (target: ScopedJumpTarget) => {
    const mine = ++generation.current;
    return showToolSource({
      load: () => jumpToScopedMessage({ store: scopedSpaceQueryStore, spaceId, channelId, target, isCurrent: () => mine === generation.current && workspaceSourceCurrent(accountId, source) }),
      success: "loaded",
      isCurrent: () => mine === generation.current && workspaceSourceCurrent(accountId, source),
      open: () => { const conversation = conversationSource(source); return conversation && onOpenSource ? onOpenSource(conversation) : false; },
      reveal: () => {
        const rows = scopedSpaceQueryStore.getState().entries[scopedChannelMessagesKey(spaceId, channelId)];
        const message = rows?.kind === "messages" ? rows.messages.find(row => "messageId" in target ? row.messageId === target.messageId : row.createOperationId === target.createOperationId) : null;
        if (message && workspaceSourceCurrent(accountId, source)) publishWorkspaceJump(accountId, spaceId, channelId, message.messageId);
      },
    });
  }, [accountId, spaceId, channelId, source, onOpenSource]);
  const naming = useMemo(() => ({ localAccountId: accountId, localName, youLabel: messages.messages.authorYou, contacts, memberNames: scopedMemberNames(members?.kind === "members" ? members.members : []) }), [accountId, localName, messages.messages.authorYou, contacts, members]);
  if (availability !== "ready" || channel === null) return <SourceUnavailable loading={availability === "loading"} />;
  return <div className="workspace-source-tool">{kind === "members" ? <ScopedMemberPanel spaceId={spaceId} isOwner={space?.isOwner ?? false} isAdmin={space?.isAdmin ?? false} permissions={data.permissions} entry={members} moderationEntry={moderation} rolesEntry={roles} contacts={contacts} onSnapshot={onSnapshot} onClose={onClose} /> : kind === "pins" ? <ScopedPinnedPanel spaceId={spaceId} channelId={channelId} channelName={group?.name ?? channel.name} pinnedCount={channel.pinnedCount} naming={naming} onClose={onClose} onJump={messageId => jump({ messageId })} /> : <ScopedSharedContent group={source.kind === "group"} spaceId={spaceId} channelId={channelId} channelName={group?.name ?? channel.name} naming={naming} signal={entry?.kind === "messages" ? entry.messages[0]?.createOperationId ?? null : null} onShow={createOperationId => jump({ createOperationId })} onBack={onClose} />}</div>;
}
