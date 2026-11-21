import { ChevronDown, ChevronUp, Headphones, HeadphoneOff, Mic, MicOff,
  PhoneOff } from "lucide-react";
import type { ReactNode } from "react";
import { useDmCallSpeakers } from "../messages/calls/useDmCallSpeakers";
import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { CameraIconButton } from "./CameraViews";
import { useCamera } from "./cameraHooks";
import { useMobileCallElapsed } from "../../mobile/useMobileCallElapsed";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import type { CallStripModel } from "./useCallStrip";
import { CallAvatar } from "./CallParticipant";
import { SoundboardCallButton } from "../soundboard/SoundboardCallButton";
import { SoundboardPlayedChip } from "../soundboard/SoundboardPlayedChip";
import "./call-media.css";

export function CallStrip({ model, auxiliary, talk, localSpeaking }: {
  model: CallStripModel; auxiliary?: ReactNode; talk?: ReactNode; localSpeaking?: boolean;
}) {
  const { messages } = useI18n(), camera = useCamera();
  const mobile = isMobileRuntime();
  const flagsDisabled = model.busy || model.flagsDisabled;
  return <section className="call-strip" data-call-strip="" data-mobile={mobile || undefined}
    data-allow={model.allow ?? undefined}
    aria-label={model.name} data-expanded={model.expanded}>
    <CallSummary model={model} localSpeaking={localSpeaking} named />
    {auxiliary && <div className="call-strip-auxiliary">{auxiliary}</div>}
    {mobile && <div className="call-strip-actions" role="group"
      aria-label={messages.voice.callControls}>
      <HubIconButton label={messages.voice.mute} pressed={model.muted} disabled={flagsDisabled}
        icon={model.muted ? <MicOff size={18} /> : <Mic size={18} />}
        onClick={() => model.toggle("mute")} />
      <HubIconButton label={messages.voice.deafen} pressed={model.deafened} disabled={flagsDisabled}
        icon={model.deafened ? <HeadphoneOff size={18} /> : <Headphones size={18} />}
        onClick={() => model.toggle("deafen")} />
      <CameraIconButton mayStream={model.canShare}
        disabled={model.busy || (!camera.on && !model.ready)} />
      <SoundboardCallButton model={model} />
      <HubIconButton label={model.leaveLabel} tone="danger" disabled={model.busy}
        icon={<PhoneOff size={18} />} onClick={model.leave} />
    </div>}
    {talk && <div className="call-strip-ptt">{talk}</div>}
    {mobile && <SoundboardPlayedChip model={model} />}
  </section>;
}

/**
 * The call's summary, one button that expands or collapses its stage: the people (four, then
 * +N), the call's name where the page does not say it already (`named`), its state and how long
 * it has run. The strip over another page wears it, and so does the call's own place
 * (`CallPlaceBar`).
 */
export function CallSummary({ model, localSpeaking, named }: {
  model: CallStripModel; localSpeaking?: boolean; named: boolean;
}) {
  const { messages } = useI18n();
  const elapsed = useMobileCallElapsed(model.sinceMs);
  const dm = useDmCallSpeakers(model.scope.kind === "dm" ? model.scope.callId : "");
  const shown = model.people.slice(0, 4);
  return <button type="button" className="call-strip-summary"
    aria-label={named ? undefined : model.name}
    aria-description={shown.map(person => [person.name,
      person.video ? messages.screenShare.camera
        : person.live ? messages.screenShare.screen : null,
    ].filter(Boolean).join(", ")).join("; ")}
    onClick={model.expanded ? model.collapse : model.expand}
    aria-expanded={model.expanded}>
    <span className="call-strip-people" aria-hidden="true">
      {shown.map(person => <CallAvatar key={person.key} person={person}
        scope={model.scope} dm={dm} localSpeaking={localSpeaking} />)}
      {model.people.length > 4 && <span>+{model.people.length - 4}</span>}
    </span>
    <span className="call-strip-label">{named && <strong dir="auto">{model.name}</strong>}
      <small>{model.status}{elapsed && <> {" \u00b7 "}
        <time aria-label={`${messages.calls.inCall} ${elapsed}`}>{elapsed}</time>
      </>}</small>
    </span>
    {model.expanded ? <ChevronUp size={18} /> : <ChevronDown size={18} />}
  </button>;
}
