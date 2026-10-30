import { memo, type ReactNode } from "react";
import { ScreenShare, Video } from "lucide-react";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { ScopedVoiceTile, ScopedVoiceListRow } from "../scopedSpaces/ScopedVoiceTile";
import type { VoiceTileModel } from "../scopedSpaces/voiceStageModel";
import { callMediaRuntime } from "./callMediaRuntime";
import { callPeer, callPersonSpeaks, type CallScope } from "./callPeopleModel";

/** `dm` is the DM call's speakers, read once by the surface that lists the people. */
function useCallSpeaking(person: VoiceTileModel, scope: CallScope, dm: readonly string[]) {
  return useScopedVoiceStore(state => callPersonSpeaks(person, scope, state.speakers, dm));
}

export const CallParticipant = memo(function CallParticipant({ person, scope, dm, picture,
  compact }: {
  person: VoiceTileModel; scope: CallScope; dm: readonly string[]; picture?: ReactNode;
  compact: boolean;
}) {
  const speaking = useCallSpeaking(person, scope, dm);
  // Only the DM friend's tile is one button, and not while it holds a Watch button; every other
  // tile keeps its menu on right-click and keys.
  const props = { tile: person, speaking,
    spaceId: scope.kind === "scoped" ? scope.spaceId : undefined,
    pressable: scope.kind === "dm" && !person.live,
    onWatch: () => void callMediaRuntime.watchScreen(callPeer(person)) };
  return compact ? <ScopedVoiceListRow {...props} /> :
    <ScopedVoiceTile {...props} picture={picture} />;
});

export const CallAvatar = memo(function CallAvatar({ person, scope, dm, localSpeaking }: {
  person: VoiceTileModel; scope: CallScope; dm: readonly string[]; localSpeaking?: boolean;
}) {
  const known = useCallSpeaking(person, scope, dm);
  const speaking = person.isLocal ? localSpeaking ?? known : known;
  return <span data-speaking={speaking || undefined}>
    <HubAvatar seed={person.accountId} name={person.name} size="xs" />
    {person.video ? <Video size={10} /> : person.live ? <ScreenShare size={10} /> : null}
  </span>;
});
