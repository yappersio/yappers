import { ChevronDown, ChevronUp, Headphones, HeadphoneOff, Mic, MicOff,
  PhoneOff, ScreenShare, Video } from "lucide-react";
import type { ReactNode } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { CameraIconButton } from "../screenShare/CameraViews";
import { ShareScreenIconButton } from "../screenShare/ScreenSharePanelSection";
import { useCamera } from "../screenShare/cameraHooks";
import { useScreenShareCapabilities } from "../screenShare/useScreenShare";
import { useMobileCallElapsed } from "../../mobile/useMobileCallElapsed";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import type { CallStripModel } from "./useCallStrip";
import { CallAvatar } from "./CallParticipant";
import "./call-media.css";

export function CallStrip({ model, floatingTile, auxiliary, talk, localSpeaking }: {
  model: CallStripModel; floatingTile?: ReactNode; auxiliary?: ReactNode;
  talk?: ReactNode; localSpeaking?: boolean;
}) {
  const { messages } = useI18n(), camera = useCamera();
  const capabilities = useScreenShareCapabilities();
  const elapsed = useMobileCallElapsed(model.sinceMs), mobile = isMobileRuntime();
  const shown = model.people.slice(0, 4);
  const label = `${model.expanded ? messages.voice.collapseCall : messages.voice.expandCall}: `;
  const flagsDisabled = model.busy || model.flagsDisabled;
  return <section className="call-strip" data-call-strip="" data-mobile={mobile || undefined}
    aria-label={model.name} data-expanded={model.expanded}>
    <button type="button" className="call-strip-summary"
      aria-description={shown.map(person => [person.name,
        person.video ? messages.screenShare.camera
          : person.live ? messages.screenShare.screen : null,
      ].filter(Boolean).join(", ")).join("; ")}
      onClick={model.expanded ? model.collapse : model.expand}
      aria-expanded={model.expanded} aria-label={label + model.name}>
      <span className="call-strip-people" aria-hidden="true">
        {shown.map(person => <CallAvatar key={person.key} person={person}
          scope={model.scope} localSpeaking={localSpeaking} />)}
        {model.people.length > 4 && <span>+{model.people.length - 4}</span>}
      </span>
      <span className="call-strip-label"><strong dir="auto">{model.name}</strong>
        <small>{model.status}{elapsed && <> {" \u00b7 "}
          <time aria-label={`${messages.calls.inCall} ${elapsed}`}>{elapsed}</time>
        </>}</small>
      </span>
      {model.expanded ? <ChevronUp size={18} /> : <ChevronDown size={18} />}
    </button>
    {auxiliary && <div className="call-strip-auxiliary">{auxiliary}</div>}
    <div className="call-strip-actions" role="group" aria-label={messages.voice.callControls}>
      <HubIconButton label={messages.voice.mute} pressed={model.muted} disabled={flagsDisabled}
        icon={model.muted ? <MicOff size={18} /> : <Mic size={18} />}
        onClick={() => model.toggle("mute")} />
      <HubIconButton label={messages.voice.deafen} pressed={model.deafened} disabled={flagsDisabled}
        icon={model.deafened ? <HeadphoneOff size={18} /> : <Headphones size={18} />}
        onClick={() => model.toggle("deafen")} />
      {camera.available ? <CameraIconButton
        disabled={model.busy || (!camera.on && (!model.ready || !model.canShare))} /> :
        <HubIconButton label={messages.screenShare.cameraOn} disabled icon={<Video size={18} />} />}
      {!mobile && capabilities?.canCapture ? <ShareScreenIconButton
        description={messages.screenShare.goLiveHere} canShare={model.ready && model.canShare}
        size="md" part="strip-share" /> : <HubIconButton
          label={messages.screenShare.shareScreen} disabled icon={<ScreenShare size={18} />} />}
      <HubIconButton label={messages.voice.leaveShort} tone="danger" disabled={model.busy}
        icon={<PhoneOff size={18} />} onClick={model.leave} />
    </div>
    {talk && <div className="call-strip-ptt">{talk}</div>}
    {!model.expanded && floatingTile && <div className="call-strip-floating">{floatingTile}</div>}
  </section>;
}
