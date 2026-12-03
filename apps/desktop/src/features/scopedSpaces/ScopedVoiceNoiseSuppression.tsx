import { useI18n } from "../../i18n/I18nProvider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import { setScopedVoiceNoiseSuppression } from "./scopedVoiceActions";
import { scopedVoiceStore, useScopedVoiceStore } from "./scopedVoiceStore";

/**
 * The AI noise suppression's switch (test round 1, T17): off by default; on, it
 * filters the microphone on this device before the rest of the chain, in
 * every voice channel and call and in the microphone test. The switch shows
 * the backend's setting -- the default, off, until it is read, when it cannot
 * be changed -- and is busy while its own command runs; another voice command
 * running waits it out.
 */
export function ScopedVoiceNoiseSuppression() {
  const known = useScopedVoiceStore((state) => state.voice !== null);
  const enabled = useScopedVoiceStore((state) => state.voice?.aiNoiseSuppression ?? false);
  const pending = useScopedVoiceStore((state) => state.pending);
  return (
    <ScopedVoiceNoiseSuppressionSwitch
      enabled={enabled}
      disabled={!known || (pending !== null && pending !== "noiseSuppression")}
      busy={pending === "noiseSuppression"}
      onChange={(next) => void setScopedVoiceNoiseSuppression(scopedVoiceStore, next)}
    />
  );
}

/** The switch itself, presentational so it renders without the store. */
export function ScopedVoiceNoiseSuppressionSwitch({
  enabled,
  disabled,
  busy,
  onChange,
}: {
  enabled: boolean;
  disabled: boolean;
  busy: boolean;
  onChange(enabled: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.voice;
  return (
    <HubSwitch
      checked={enabled}
      disabled={disabled}
      busy={busy}
      label={text.aiNoiseSuppression}
      description={text.aiNoiseSuppressionHint}
      onCheckedChange={onChange}
    />
  );
}
