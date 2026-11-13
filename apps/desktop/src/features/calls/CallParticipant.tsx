import { memo, useEffect, useRef, type MouseEvent } from "react";
import { ScreenShare, Video } from "lucide-react";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { usePersonProfileHost } from "../profile/PersonProfileHost";
import { useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import { useNameLook } from "../scopedSpaces/ScopedRoleName";
import { useVoiceParticipantMenu } from "../scopedSpaces/ScopedVoiceParticipantMenu";
import { ScopedVoiceTile, VoiceVideoFace, voicePathLabel,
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
  callRole, flipKey, onFocus, pressable }: {
  person: VoiceTileModel; scope: CallScope; dm: readonly string[]; video?: VoiceTileVideo;
  /** In a one-to-one call: the whole-stage picture, or the small draggable one. */
  callRole?: "big" | "pip";
  /** The call's stable key, so a card moving between the grid and the enlarged slot animates. */
  flipKey?: string;
  /** A tile without a camera enlarges when its face is pressed. */
  onFocus?(): void;
  /** A DM friend's click opens their menu; a one-to-one call uses the click to swap instead. */
  pressable?: boolean;
}) {
  const { messages } = useI18n();
  const speaking = useCallSpeaking(person, scope, dm);
  // Only the DM friend's tile is one button while it has no picture; every other tile keeps its
  // menu on right-click and keys.
  const props = { tile: person, speaking,
    spaceId: scope.kind === "scoped" ? scope.spaceId : undefined,
    pressable: pressable ?? (scope.kind === "dm" && !person.live && !onFocus),
    onWatch: () => void callMediaRuntime.watchScreen(callPeer(person)),
    callRole, flipKey,
  };
  if (!video) return <ScopedVoiceTile {...props} onActivate={onFocus}
    activateLabel={messages.voice.personFocus(person.name)} />;
  return <ScopedVoiceTile {...props} video={video} />;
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
    data-flip-key={person.key}
    data-fullscreen={fullscreen || undefined} data-speaking={speaking || undefined}
    onClick={event => {
      if ((event.target as Element).closest("[data-part='video']")) press(event);
    }}>
    <VoiceVideoFace tile={person} video={face} menu={menu.targetProps} lookStyle={look.style} />
    {menu.layer}
  </div>);
}

/**
 * The enlarged card of a person whose camera is off: their avatar and state at the stage's size,
 * a press anywhere returning them to the grid.
 */
export function CallFocusAvatar({ person, scope, dm, onFocus }: {
  person: VoiceTileModel; scope: CallScope; dm: readonly string[]; onFocus(): void;
}) {
  return <div className="call-focus-card" data-call-focus-card="" data-avatar=""
    data-flip-key={person.key} onClick={onFocus}>
    <ul className="call-focus-avatar-list" aria-label={person.name}>
      <CallParticipant person={person} scope={scope} dm={dm} flipKey={person.key} />
    </ul>
  </div>;
}

/** How long a click waits for a second one before it counts as a single click. */
const DOUBLE_CLICK_MS = 250;

/** One face of a call too small for the grid: the avatar and its speaking ring, nothing else. */
export const CallCompactFace = memo(function CallCompactFace({ person, scope, dm }: {
  person: VoiceTileModel; scope: CallScope; dm: readonly string[];
}) {
  const { messages } = useI18n();
  const speaking = useCallSpeaking(person, scope, dm);
  const profile = usePersonProfileHost();
  return <li className="call-compact-face" data-speaking={speaking || undefined}>
    <HubTooltip content={person.name}>
      {profile === null ? (
        <span tabIndex={0} aria-label={person.name}>
          <HubAvatar seed={person.accountId} name={person.name} size="xl" speaking={speaking}
            standalone={false} />
        </span>
      ) : (
        <button type="button" className="call-compact-face-open"
          aria-label={messages.messages.openProfile(person.name)}
          aria-haspopup="dialog" data-focus-origin="person-profile-trigger"
          onClick={(event) => profile(person.accountId, event.currentTarget)}>
          <HubAvatar seed={person.accountId} name={person.name} size="xl" speaking={speaking}
            standalone={false} />
        </button>
      )}
    </HubTooltip>
  </li>;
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
