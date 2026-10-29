import { memo, type ReactNode } from "react";
import { ScreenShare, Video } from "lucide-react";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { ScopedVoiceTile, ScopedVoiceListRow } from "../scopedSpaces/ScopedVoiceTile";
import type { VoiceTileModel } from "../scopedSpaces/voiceStageModel";
import { useDmCallSpeakers } from "../messages/calls/useDmCallSpeakers";
import { callMediaRuntime } from "./callMediaRuntime";
import { callPeer, callPersonSpeaks, type CallScope } from "./callPeopleModel";

function useCallSpeaking(person: VoiceTileModel, scope: CallScope): boolean {
  const scoped = useScopedVoiceStore(state => scope.kind === "scoped" &&
    callPersonSpeaks(person, scope, state.speakers, []));
  const dm = useDmCallSpeakers(scope.kind === "dm" ? scope.callId : "");
  return scope.kind === "scoped" ? scoped : scope.ready && !person.muted &&
    !person.deafened && dm.includes(person.accountId);
}

export const CallParticipant = memo(function CallParticipant({ person, scope, picture, compact }: {
  person: VoiceTileModel; scope: CallScope; picture?: ReactNode; compact: boolean;
}) {
  const speaking = useCallSpeaking(person, scope);
  const props = { tile: person, speaking,
    spaceId: scope.kind === "scoped" ? scope.spaceId : undefined,
    pressable: true, onWatch: () => void callMediaRuntime.watchScreen(callPeer(person)) };
  return compact ? <ScopedVoiceListRow {...props} /> :
    <ScopedVoiceTile {...props} picture={picture} />;
});

export const CallAvatar = memo(function CallAvatar({ person, scope, localSpeaking }: {
  person: VoiceTileModel; scope: CallScope; localSpeaking?: boolean;
}) {
  const known = useCallSpeaking(person, scope);
  const speaking = person.isLocal ? localSpeaking ?? known : known;
  return <span data-speaking={speaking || undefined}>
    <HubAvatar seed={person.accountId} name={person.name} size="xs" />
    {person.video ? <Video size={10} /> : person.live ? <ScreenShare size={10} /> : null}
  </span>;
});
