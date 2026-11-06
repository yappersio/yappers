import { memo, useEffect, useRef, type MouseEvent } from "react";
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
import { StageFullscreenButton, useFullscreenStage } from "./StreamStage";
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
 * the corner label, this device's own controls), filling the stage above the others, with Full
 * screen as a watched stream has it (`useFullscreenStage`): the button among the controls, a
 * double click on the picture, Escape out. A single click returns the card to the grid.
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
  const { fullscreen, toggle, present } = useFullscreenStage(true);
  // A double click goes full screen: the single click it starts with waits that long first.
  const pending = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => clearTimeout(pending.current ?? undefined), []);
  const press = (event: MouseEvent<HTMLElement>) => {
    clearTimeout(pending.current ?? undefined);
    pending.current = null;
    if (event.detail >= 2) toggle();
    else if (!fullscreen) pending.current = setTimeout(video.onFocus, DOUBLE_CLICK_MS);
  };
  const face = { ...video, onFocus: () => undefined,
    controls: <>{video.controls}<StageFullscreenButton fullscreen={fullscreen}
      onToggle={toggle} /></> };
  return present(<div className="call-focus-card" data-call-focus-card="" data-video=""
    data-fullscreen={fullscreen || undefined} data-speaking={speaking || undefined}
    onClick={event => {
      if ((event.target as Element).closest("[data-part='video']")) press(event);
    }}>
    <VoiceVideoFace tile={person} video={face} menu={menu.targetProps} lookStyle={look.style} />
    {menu.layer}
  </div>);
}

/** How long a click waits for a second one before it counts as a single click. */
const DOUBLE_CLICK_MS = 250;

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
