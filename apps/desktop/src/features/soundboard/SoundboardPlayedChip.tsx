// The chip above the call bar that says who played what (design 2026-11-18 soundboard.md 6.2):
// "Aylin played Airhorn" for a few seconds after each `soundboard-played`, or "Muted" with an
// Unmute action when the local master or the sender's own mute dropped it. The sound is named
// from its pack and the person from the call's people, never from prose. One polite live
// region, not one per tile. A personal sound ("My sounds") is named by its play; while this device
// fetches its clip the chip says it is downloading, and when no device that holds it answers it
// says so instead of staying silent.

import { AudioLines } from "lucide-react";
import { useEffect, useState } from "react";

import type { SoundboardPlayed } from "../../bridge/soundboardBridge";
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

function soundName(event: SoundboardPlayed, state: SoundboardState, text: SoundboardText): string {
  const sound = event.sound;
  if (sound.kind === "default") {
    const entry = defaultSoundEntry(sound.id);
    return entry === null ? text.unknownSound : text.default[entry.key];
  }
  if (sound.kind === "personal") return event.personal?.name ?? text.unknownSound;
  const found = state.spacePacks[sound.spaceId]?.sounds.find((candidate) => candidate.soundId === sound.soundId);
  return found?.name ?? text.unknownSound;
}

export function SoundboardPlayedChip({ model }: { model: CallStripModel }) {
  const { messages } = useI18n();
  const text = messages.voice.soundboard;
  useSoundboardPlayedEvents();
  const actions = useSoundboardActions();
  const last = useSoundboardStore((state) => state.lastPlayed);
  const unreachable = useSoundboardStore((state) => state.unreachable);
  const [shown, setShown] = useState<number | null>(null);
  // The newest of a play and an unreachable clip shows.
  const newest = Math.max(last?.serial ?? 0, unreachable?.serial ?? 0);
  useEffect(() => {
    if (newest === 0) return undefined;
    setShown(newest);
    const timer = window.setTimeout(() => setShown(null), CHIP_MS);
    return () => window.clearTimeout(timer);
  }, [newest]);

  const event = last !== null && last.serial === shown ? last.event : null;
  const missed = unreachable !== null && unreachable.serial === shown;
  let words: string | null = missed ? text.personalUnreachable : null;
  if (event !== null) {
    const sound = soundName(event, soundboardStore.getState(), text);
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
      {missed && words !== null && (
        <div className="soundboard-chip" data-unreachable="">
          <AudioLines size={14} aria-hidden="true" />
          <span className="soundboard-chip-text">{words}</span>
        </div>
      )}
      {event !== null && words !== null && (
        <div className="soundboard-chip" data-muted={event.muted || undefined} data-pending={event.pending || undefined}>
          <AudioLines size={14} aria-hidden="true" />
          <span className="soundboard-chip-text" dir="auto">{words}</span>
          {event.pending && !event.muted && <span className="soundboard-chip-muted">{text.downloading}</span>}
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
