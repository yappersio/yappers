import { useI18n } from "../../i18n/I18nProvider";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";

import { setScopedVoiceSystemEcho } from "./scopedVoiceActions";
import { scopedVoiceStore, useScopedVoiceStore } from "./scopedVoiceStore";

/**
 * The switch that lets the echo canceller hear the whole system's sound, so what other apps play on
 * the speakers does not leave through the microphone. Windows and Mac show it. It is off until
 * the person turns it on: macOS asks them for the system's sound, and on headphones it does nothing.
 */
export function ScopedVoiceSystemEcho() {
  const enabled = useScopedVoiceStore((state) => state.voice?.systemEcho ?? null);
  const pending = useScopedVoiceStore((state) => state.pending);
  if (enabled === null) return null;
  return (
    <ScopedVoiceSystemEchoSwitch
      enabled={enabled}
      disabled={pending !== null && pending !== "systemEcho"}
      busy={pending === "systemEcho"}
      onChange={(next) => void setScopedVoiceSystemEcho(scopedVoiceStore, next)}
    />
  );
}

/** The switch itself, presentational so it renders without the store. */
export function ScopedVoiceSystemEchoSwitch({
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
      label={text.systemEcho}
      description={text.systemEchoHint}
      onCheckedChange={onChange}
    />
  );
}
