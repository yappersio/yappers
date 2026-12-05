import { useMemo } from "react";
import { useLocation, useNavigate } from "react-router";
import { useCurrentSession } from "../../state/session/currentSession";
import { useI18n } from "../../i18n/I18nProvider";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { productLocationState } from "../../app/router/routeDescriptors";
import { useScopedSpaceQuery } from "../scopedSpaces/scopedSpaceQueryStore";
import { scopedChannelsKey,
  scopedVoiceParticipantsKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { useOffline } from "../../app/shell/connectivityModel";
import { useActiveCallOwner } from "./useCallMedia";
import { callStripAdapter, dmCallPeople } from "./callStripAdapter";
import { useScopedNaming } from "../scopedSpaces/useScopedNaming";
import { voiceParticipantName } from "../scopedSpaces/voiceStageModel";
import { usePeerName } from "../messages/calls/dmCallPeer";
import { useDmCallStore } from "../messages/calls/dmCallStore";
import { useGroups } from "../groups/groupData";
import { useGroupLabel } from "../groups/groupMembers";
import { useLiveKeys } from "../screenShare/streamersStore";
import { useAnnouncedStreams } from "../screenShare/screenShareStore";
import { useShareState } from "../screenShare/useScreenShare";
import { cameraPublisher } from "../screenShare/publishers";
import { callPeople } from "./callPeopleModel";
import { useHeldVoicePresence } from "../scopedSpaces/voicePresenceStore";
import type { ScopedVoiceParticipant } from "../../bridge/scopedVoiceBridge";
import { openCanvasCallIfActive, useCallExpanded, setCallExpanded } from "./callPresentation";

const NO_PARTICIPANTS: readonly ScopedVoiceParticipant[] = [];
export function useCallStrip() {
  const session = useCurrentSession(), { messages } = useI18n();
  const location = useLocation(), navigate = useNavigate();
  const accountId = useCanonicalStore(state => state.loadState.kind === "ready" &&
    state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId : "");
  const owner = useActiveCallOwner();
  const allow = useDmCallStore(state => state.accountId === accountId ? state.allow : null);
  const channel = owner?.kind === "scoped" ? owner.channel : undefined;
  const call = owner?.kind === "dm" ? owner.call : null;
  const peerName = usePeerName(call?.peerAccountId ?? "");
  const selfName = useCanonicalStore(state => state.loadState.kind === "ready" &&
    state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.profile?.displayName ?? messages.voice.you
      : messages.voice.you);
  const groups = useGroups(accountId), groupLabel = useGroupLabel();
  const group = groups.groups.find(group => group.groupId === channel?.spaceId);
  const channels = useScopedSpaceQuery(accountId, scopedChannelsKey(channel?.spaceId ?? ""));
  const entry = useScopedSpaceQuery(accountId,
    scopedVoiceParticipantsKey(channel?.spaceId ?? "", channel?.channelId ?? ""));
  const participants = entry?.kind === "voiceParticipants" ? entry.participants : NO_PARTICIPANTS;
  const naming = useScopedNaming(channel?.spaceId ?? null, participants);
  // The round trips the call's path marks and relay chips show, read from the voice panel's hold.
  const presence = useHeldVoicePresence(channel?.spaceId ?? "", channel?.channelId ?? "");
  const liveScreens = useLiveKeys(channel?.spaceId ?? "", channel?.channelId ?? "");
  const streams = useAnnouncedStreams(), share = useShareState();
  const cameraShare = useShareState(cameraPublisher);
  const offline = useOffline();
  const adapter = useMemo(() => callStripAdapter(owner, accountId, messages, offline),
    [owner, accountId, messages, offline]);
  const key = adapter?.key ?? "";
  const chosenExpanded = useCallExpanded(key);
  const target = group ? `/messages/groups/${group.groupId}` : adapter?.target ?? "";
  const expanded = chosenExpanded && location.pathname === target;
  const ready = adapter?.ready ?? false;
  const scope = adapter?.scope ?? { kind: "dm" as const, callId: "", ready: false };
  const people = useMemo(() => {
    if (channel) return callPeople(participants, ready,
      person => voiceParticipantName(person, naming), liveScreens, streams, presence.links);
    if (owner?.kind !== "dm") return [];
    return dmCallPeople(owner.call, owner.state.state, accountId, selfName, peerName,
      share, cameraShare, streams);
  }, [participants, ready, naming, liveScreens, streams, presence.links, channel !== undefined,
    call, accountId, selfName, peerName, adapter?.muted, adapter?.deafened, share.surface,
    share.phase, cameraShare.surface, cameraShare.phase]);
  if (!session || !adapter) return null;
  const name = channel ? (group ? groupLabel(group) : null) ?? (channels?.kind === "channels" ?
    channels.channels.find(c => c.channelId === channel.channelId)?.name : null)
      ?? messages.voice.panelLabel : peerName;
  return { ...adapter, name, people, scope, expanded, flagsDisabled: false,
    allow,
    status: allow === "microphone" ? messages.calls.allowMicrophone
      : allow === "camera" ? messages.calls.allowCamera : adapter.status,
    sinceMs: channel ? people[0]?.sinceMs ?? null : call?.connectedAtMs ?? null,
    expand() { setCallExpanded(key, true);
      // On a Canvas the floating panel is the call's place; do not leave the Canvas for it.
      if (openCanvasCallIfActive()) return;
      if (location.pathname !== target) {
        void navigate(target, { state: productLocationState(accountId) });
      }
    },
    collapse() { setCallExpanded(key, false); },
  };
}
export type CallStripModel = NonNullable<ReturnType<typeof useCallStrip>>;
