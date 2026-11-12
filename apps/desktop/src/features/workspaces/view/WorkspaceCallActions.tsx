/**
 * The classic call actions in a Canvas chat window's header. A direct message shows the same
 * voice/video pair as `ConversationHeader`; a group shows its call pair. A Space text channel
 * shows none -- Join/Leave belongs to a voice-channel source or the voice panel, never to a text
 * channel. In the call the pair becomes the classic red hang-up and camera toggle, and a "Show
 * call" control reopens the Canvas call panel after the reader hid it.
 */
import { Phone, PhoneCall, PhoneOff, Video } from "lucide-react";
import { useState } from "react";

import type { GroupInfo } from "../../../bridge/groupsBridge";
import { useI18n } from "../../../i18n/I18nProvider";
import { toast } from "../../../shared/ui/overlay/toast";
import { HubIconButton } from "../../../shared/ui/primitive/HubButton";
import { CameraIconButton } from "../../calls/CameraViews";
import { useCamera } from "../../calls/cameraHooks";
import { useActiveCallOwner } from "../../calls/useCallMedia";
import { heldCallOwner } from "../../calls/activeCallOwner";
import { refreshGroups, useGroups } from "../../groups/groupData";
import { useGroupsCopy } from "../../groups/groupsCopy";
import { joinGroupConversationCall } from "../../groups/groupVoice";
import { DmCallButton } from "../../messages/calls/DmCallButton";
import { usePeerName } from "../../messages/calls/dmCallPeer";
import { scopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";
import { leaveScopedVoiceChannel } from "../../scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore } from "../../scopedSpaces/scopedVoiceStore";
import type { ConversationSource } from "../model/types";
import { showCanvasCallPanel, useCanvasCallPanel } from "../state/canvasCallPanel";

function ShowCallButton() {
  const { messages } = useI18n();
  const panel = useCanvasCallPanel();
  if (!panel.hidden) return null;
  return <HubIconButton size="compact" label={messages.calls.showCall} data-workspace-call="show"
    icon={<PhoneCall size={14} aria-hidden="true" />} onClick={() => { showCanvasCallPanel(); }} />;
}

function HangUpButton({ disabled = false }: { disabled?: boolean }) {
  const { messages } = useI18n();
  return <HubIconButton size="compact" tone="danger" label={messages.calls.hangUp}
    data-workspace-call="hang-up" disabled={disabled} icon={<PhoneOff size={14} aria-hidden="true" />}
    onClick={() => void leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore)} />;
}

function DmCallActions({ peerId }: { peerId: string }) {
  const name = usePeerName(peerId);
  const camera = useCamera();
  const owner = useActiveCallOwner();
  const held = heldCallOwner(owner);
  const inCall = held?.kind === "dm" && held.call.peerAccountId === peerId;
  return <>
    {inCall && <ShowCallButton />}
    <DmCallButton peerAccountId={peerId} name={name} video={false} />
    {camera.available && <DmCallButton peerAccountId={peerId} name={name} video />}
  </>;
}

function GroupCallActions({ groupId, accountId }: { groupId: string; accountId: string }) {
  const copy = useGroupsCopy();
  const groups = useGroups(accountId);
  const group: GroupInfo | null = groups.groups.find(row => row.groupId === groupId) ?? null;
  const owner = useActiveCallOwner();
  const camera = useCamera();
  const [busy, setBusy] = useState(false);
  const scoped = owner?.kind === "scoped" && owner.channel.spaceId === groupId ? owner : null;
  if (group === null) return null;
  async function join(video: boolean) {
    if (group === null || busy) return;
    setBusy(true);
    try {
      const joined = await joinGroupConversationCall(group, video);
      refreshGroups();
      if (!joined) void toast.show({ tone: "warning", title: copy.failed });
    } catch {
      void toast.show({ tone: "warning", title: copy.callBusy });
    } finally {
      setBusy(false);
    }
  }
  if (scoped !== null) return <>
    <ShowCallButton />
    <HangUpButton disabled={busy} />
    <CameraIconButton mayStream={group.canStream} disabled={busy} />
  </>;
  const disabled = busy || group.syncing || group.archived;
  return <>
    <HubIconButton size="compact" label={copy.call} data-workspace-call="join" disabled={disabled}
      icon={<Phone size={14} aria-hidden="true" />} onClick={() => void join(false)} />
    {camera.available && group.canStream && <HubIconButton size="compact" label={copy.videoCall}
      data-workspace-call="join-video" disabled={disabled} icon={<Video size={14} aria-hidden="true" />}
      onClick={() => void join(true)} />}
  </>;
}

export function WorkspaceCallActions({ source, accountId }: {
  source: ConversationSource; accountId: string;
}) {
  switch (source.kind) {
    case "dm": return <DmCallActions peerId={source.peerId} />;
    case "group": return <GroupCallActions groupId={source.groupId} accountId={accountId} />;
    case "channel": return null;
  }
}

