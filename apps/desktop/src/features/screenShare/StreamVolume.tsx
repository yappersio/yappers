import { Volume2, VolumeX } from "lucide-react";
import { useEffect } from "react";

import { MAX_STREAM_GAIN_PERCENT, type StreamVolume } from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSlider } from "../../shared/ui/primitive/HubSlider";

import {
  loadStreamVolume,
  setStreamVolume,
  shownVolume,
  useStreamVolume,
  type StreamVolumeState,
} from "./streamVolumeStore";

/** The slider moves in steps of this many percent. */
const VOLUME_STEP = 5;

/**
 * The stream volume on the watch stage (T13, SS7): a mute button and a slider up to 200 percent of
 * the sound as sent, apart from every person's volume. Held until the host has said what it is;
 * a change shows at once, and a refusal says so.
 */
export function StreamVolumeControl() {
  const state = useStreamVolume();
  useEffect(() => {
    void loadStreamVolume();
  }, []);
  return <StreamVolumeView state={state} onChange={(volume) => void setStreamVolume(volume)} />;
}

/** The control itself, presentational so it renders without the store. */
export function StreamVolumeView({
  state,
  onChange,
}: {
  state: StreamVolumeState;
  onChange(volume: StreamVolume): void;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const volume = shownVolume(state);
  const held = state.value === null;
  return (
    <div
      data-scope="stream-volume"
      data-part="root"
      data-muted={volume.muted ? "" : undefined}
      role="group"
      aria-label={text.streamVolume}
      className="hub-has-scope hub-scope-stream-volume hub-has-part hub-part-root"
    >
      <HubIconButton
        data-stage-part="mute"
        label={volume.muted ? text.unmuteStream : text.muteStream}
        pressed={volume.muted}
        disabled={held}
        icon={volume.muted ? <VolumeX size={18} /> : <Volume2 size={18} />}
        onClick={() => onChange({ ...volume, muted: !volume.muted })}
      />
      <HubSlider
        label={text.streamVolume}
        value={volume.gainPercent}
        min={0}
        max={MAX_STREAM_GAIN_PERCENT}
        step={VOLUME_STEP}
        format={text.streamVolumeValue}
        disabled={held}
        onValueCommit={(gainPercent) => onChange({ gainPercent, muted: false })}
      />
      {state.failed && (
        <p data-scope="stream-volume" data-part="failed" role="alert"
          className="hub-has-scope hub-scope-stream-volume hub-has-part hub-part-failed"
        >
          {text.streamVolumeFailed}
        </p>
      )}
    </div>
  );
}
