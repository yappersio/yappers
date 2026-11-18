import { memo, type ReactNode } from "react";
import { ScreenShare, Video } from "lucide-react";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import { usePersonProfileHost } from "../profile/PersonProfileHost";
import { useScopedVoiceStore } from "../scopedSpaces/scopedVoiceStore";
import type { VoiceTileModel } from "../scopedSpaces/voiceStageModel";
import { useI18n } from "../../i18n/I18nProvider";
import { callPersonSpeaks, type CallScope } from "./callPeopleModel";

/** `dm` is the DM call's speakers, read once by the surface that lists the people. */
function useCallSpeaking(person: VoiceTileModel, scope: CallScope, dm: readonly string[]) {
  return useScopedVoiceStore(state => callPersonSpeaks(person, scope, state.speakers, dm));
}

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

/** A person's small face in the call strip: their avatar and what they publish. */
export const CallAvatar = memo(function CallAvatar({ person, scope, dm, localSpeaking }: {
  person: VoiceTileModel; scope: CallScope; dm: readonly string[]; localSpeaking?: boolean;
}): ReactNode {
  const known = useCallSpeaking(person, scope, dm);
  const speaking = person.isLocal ? localSpeaking ?? known : known;
  return <span data-speaking={speaking || undefined}>
    <HubAvatar seed={person.accountId} name={person.name} size="xs" />
    {person.video ? <Video size={10} /> : person.live ? <ScreenShare size={10} /> : null}
  </span>;
});
