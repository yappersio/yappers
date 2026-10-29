import { createContext, useContext } from "react";
import { AudioLines, Bluetooth, Headphones, Phone, Volume2 } from "lucide-react";
import type { ScopedSpaceSummary } from "../bridge/scopedSpacesBridge";
import { useCallStrip } from "../features/calls/useCallStrip";
import { CallStrip } from "../shared/ui/media/CallStrip";
import { HubIconButton } from "../shared/ui/primitive/HubButton";
import { useMobileAudio } from "./useMobileAudio";
import { useMobileVoiceCopy } from "./mobileVoiceCopy";
import "./MobileVoice.css";

export const MobileVoiceContext = createContext<{
  accountId: string; spaces: readonly ScopedSpaceSummary[];
} | null>(null);

export function MobileVoiceBar() {
  const owner = useContext(MobileVoiceContext), model = useCallStrip();
  const audio = useMobileAudio(model?.key ?? "none", model?.ready ?? false);
  return owner && model ? <CallStrip model={model} auxiliary={<MobileAudioRouteButton audio={audio} />} /> : null;
}

export function MobileAudioRouteButton({ audio }: { audio: ReturnType<typeof useMobileAudio> }) {
  const copy = useMobileVoiceCopy(); const route = audio.live ? audio.state?.route : null;
  const icon = route === "speaker" ? <Volume2 /> : route === "earpiece" ? <Phone /> : route === "wired" ? <Headphones /> : route === "bluetooth" ? <Bluetooth /> : <AudioLines />;
  return <HubIconButton label={`${copy.output}: ${route ? copy[route] : copy.other}`} pressed={audio.live && (audio.state?.speaker ?? false)} icon={icon} disabled={!audio.live || audio.busy || !audio.state?.active || !audio.state.supported} onClick={() => void audio.toggle()} />;
}
