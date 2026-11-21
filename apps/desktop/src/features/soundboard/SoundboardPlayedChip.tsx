// The chip above the call bar that says who played what (design 2026-11-18 soundboard.md 6.2):
// "Aylin played Airhorn" for a few seconds after each `soundboard-played`, or "Muted" with an
// Unmute action when the local master or the sender's own mute dropped it. The sound is named
// from its pack and the person from the call's people, never from prose. One polite live
// region, not one per tile.

import { AudioLines } from "lucide-react";
import { useEffect, useState } from "react";

import type { SoundRef } from "../../bridge/soundboardBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import type { CallStripModel } from "../calls/useCallStrip";
import { defaultSoundEntry } from "./defaultPack";
import {
  soundboardStore,
  useSoundboardPlayedEvents,
  useSoundboardStore,
  type SoundboardState,
} from "./soundboardStore";
import { useSoundboardActions, type SoundboardText } from "./useSoundboard";

/** How long the chip stays after a play. */
const CHIP_MS = 4_000;

function soundName(sound: SoundRef, state: SoundboardState, text: SoundboardText): string {
  if (sound.kind === "default") {
    const entry = defaultSoundEntry(sound.id);
    return entry === null ? text.unknownSound : text.default[entry.key];
  }
  const found = state.spacePacks[sound.spaceId]?.sounds.find((candidate) => candidate.soundId === sound.soundId);
  return found?.name ?? text.unknownSound;
}

export function SoundboardPlayedChip({ model }: { model: CallStripModel }) {
  const { messages } = useI18n();
  const text = messages.voice.soundboard;
  useSoundboardPlayedEvents();
  const actions = useSoundboardActions();
  const last = useSoundboardStore((state) => state.lastPlayed);
  const [shown, setShown] = useState<number | null>(null);
  useEffect(() => {
    if (last === null) return undefined;
    setShown(last.serial);
    const timer = window.setTimeout(() => setShown(null), CHIP_MS);
    return () => window.clearTimeout(timer);
  }, [last?.serial]);

  const event = last !== null && last.serial === shown ? last.event : null;
  let words: string | null = null;
  if (event !== null) {
    const sound = soundName(event.sound, soundboardStore.getState(), text);
    const sender = model.people.find((person) => person.accountId === event.senderAccountId)?.name;
    words = event.local ? text.youPlayed(sound) : text.played(sender ?? text.someone, sound);
  }
  const unmute = () => {
    if (event === null) return;
    const settings = soundboardStore.getState().settings;
    if (settings.muted) {
      actions.setMuted(false);
      return;
    }
    const peer = settings.peers[event.senderAccountId];
    if (peer !== undefined) actions.setPeer(event.senderAccountId, { ...peer, muted: false }, true);
  };

  return (
    <div className="soundboard-chip-slot" aria-live="polite">
      {event !== null && words !== null && (
        <div className="soundboard-chip" data-muted={event.muted || undefined}>
          <AudioLines size={14} aria-hidden="true" />
          <span className="soundboard-chip-text" dir="auto">{words}</span>
          {event.muted && (
            <>
              <span className="soundboard-chip-muted">{text.mutedChip}</span>
              <HubButton size="xs" variant="link" onClick={unmute}>{text.unmuteAction}</HubButton>
            </>
          )}
        </div>
      )}
    </div>
  );
}
