import { useEffect, useRef } from "react";
import { AudioLines, Bluetooth, Headphones, Phone, Volume2 } from "lucide-react";
import { useCallStrip } from "../features/calls/useCallStrip";
import { useScreenShareStartNotice } from "../features/calls/useScreenShareStartNotice";
import { CallStrip } from "../features/calls/CallStrip";
import { retryScopedVoiceMedia } from "../features/scopedSpaces/scopedVoiceActions";
import { scopedVoiceStore, useScopedVoiceStore } from "../features/scopedSpaces/scopedVoiceStore";
import { useI18n } from "../i18n/I18nProvider";
import { openAppSettings, refusalNeedsSettings } from "../shared/platform/appSettings";
import { toast } from "../shared/ui/overlay/toast";
import { HubIconButton } from "../shared/ui/primitive/HubButton";
import { MobilePushToTalk } from "./MobilePushToTalk";
import { mobileCallAudio } from "./mobileAudioOwner";
import { useMobileAudio } from "./useMobileAudio";
import { useMobileVoiceCopy } from "./mobileVoiceCopy";
import "./MobileVoice.css";

export function MobileVoiceBar() {
  const model = useCallStrip(), { messages } = useI18n(), copy = useMobileVoiceCopy();
  useScreenShareStartNotice(model);
  const audio = useMobileAudio(model?.key ?? "none", model?.ready ?? false);
  const facts = mobileCallAudio(audio, model?.ready ?? false, model?.muted ?? false);
  const pushToTalk = useScopedVoiceStore(state => state.voice?.pushToTalk === true);
  const current = useRef(model?.key); current.current = model?.key;
  const notice = model?.mediaError ? "capture" : facts.notice;
  const reason = model?.mediaError ?? audio.state?.error ?? null;
  useEffect(() => {
    if (!model || !notice || audio.busy) return;
    const settings = notice === "bluetooth" || refusalNeedsSettings(reason);
    const title = notice === "route" ? copy.routeFailed : notice === "idle" ? copy.idleMuted :
      notice === "bluetooth" ? copy.bluetoothPermission :
        model.mediaError ? messages.voice.mediaError(model.mediaError)
          : messages.voice.connectedNoAudio;
    const key = model.key;
    // The idle mute is news, not a fault: the strip's Mute key undoes it.
    void toast.show({ tone: notice === "idle" ? "info" : "warning", title,
      dedupeKey: `mobile-audio:${key}:${notice}:${reason}`,
      action: notice === "idle" ? undefined : {
        label: settings ? messages.voice.openSettings : copy.retry, onAction: () => {
          if (current.current !== key) return;
          if (settings) openAppSettings("microphone");
          else if (notice === "route") void audio.toggle();
          else void audio.recover(() => retryScopedVoiceMedia(scopedVoiceStore));
        } } });
  }, [model?.key, notice, reason, audio.busy, audio.result, messages, copy]);
  if (!model) return null;
  return <CallStrip model={{ ...model, muted: facts.muted, flagsDisabled: facts.flagsDisabled }}
    localSpeaking={audio.state?.supported ? audio.localSpeaking : undefined}
    auxiliary={<MobileAudioRouteButton audio={audio} />}
    talk={pushToTalk ? <MobilePushToTalk key={model.key}
      disabled={model.busy || facts.flagsDisabled || facts.muted} /> : undefined} />;
}

function MobileAudioRouteButton({ audio }: { audio: ReturnType<typeof useMobileAudio> }) {
  const copy = useMobileVoiceCopy(), route = audio.live ? audio.state?.route : null;
  const icon = route === "speaker" ? <Volume2 /> : route === "earpiece" ? <Phone /> :
    route === "wired" ? <Headphones /> : route === "bluetooth" ? <Bluetooth /> : <AudioLines />;
  return <HubIconButton label={`${copy.output}: ${route ? copy[route] : copy.other}`}
    pressed={audio.live && (audio.state?.speaker ?? false)} icon={icon}
    disabled={!audio.live || audio.busy || !audio.state?.active || !audio.state.supported}
    onClick={() => void audio.toggle()} />;
}
