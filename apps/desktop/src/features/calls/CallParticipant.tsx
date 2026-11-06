import { memo } from "react";
import { ScreenShare, Video } from "lucide-react";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { useNameLook } from "../scopedSpaces/ScopedRoleName";
import { useVoiceParticipantMenu } from "../scopedSpaces/ScopedVoiceParticipantMenu";
import { ScopedVoiceTile, ScopedVoiceListRow, VoiceVideoFace, voicePathLabel,
  type VoiceTileVideo } from "../scopedSpaces/ScopedVoiceTile";
import type { VoiceTileModel } from "../scopedSpaces/voiceStageModel";
import { useI18n } from "../../i18n/I18nProvider";
import { callMediaRuntime } from "./callMediaRuntime";
import { callPeer, callPersonSpeaks, type CallScope } from "./callPeopleModel";

/** `dm` is the DM call's speakers, read once by the surface that lists the people. */
function useCallSpeaking(person: VoiceTileModel, scope: CallScope, dm: readonly string[]) {
  return useScopedVoiceStore(state => callPersonSpeaks(person, scope, state.speakers, dm));
}

export const CallParticipant = memo(function CallParticipant({ person, scope, dm, video,
  compact }: {
  person: VoiceTileModel; scope: CallScope; dm: readonly string[]; video?: VoiceTileVideo;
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
    <ScopedVoiceTile {...props} video={video} />;
});

/**
 * The enlarged card of a person whose camera shows: the same face as their card (the picture,
 * the corner label, this device's own controls), filling the stage above the others.
 */
export function CallFocusCard({ person, scope, dm, video }: {
  person: VoiceTileModel; scope: CallScope; dm: readonly string[]; video: VoiceTileVideo;
}) {
  const { messages } = useI18n();
  const speaking = useCallSpeaking(person, scope, dm);
  const look = useNameLook(person.accountId);
  const menu = useVoiceParticipantMenu({ accountId: person.accountId, name: person.name,
    isLocal: person.isLocal, spaceId: scope.kind === "scoped" ? scope.spaceId : null,
    detail: voicePathLabel(person, messages.voice) });
  return <div className="call-focus-card" data-call-focus-card="" data-video=""
    data-speaking={speaking || undefined}>
    <VoiceVideoFace tile={person} video={video} menu={menu.targetProps} lookStyle={look.style} />
    {menu.layer}
  </div>;
}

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
