// Add or edit a Space sound (design 2026-11-18 soundboard.md 6.4). Adding: pick an audio file
// (refused above 32 MiB before anything is sent), decode it here, draw the trim strip and bound
// it (the first eight seconds by default, never more), name it (32 characters) and give it one
// emoji, preview the chosen part, then Save. Only the chosen part leaves the webview, cut out of
// this decode as a WAV (the host refuses any source over eight seconds); the host normalises and
// encodes it. Editing changes the name and the emoji only. Cancel drops a read or a
// decode that is still running; while the host saves, the dialog waits. A refusal stays in the
// dialog as its typed message.

import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";

import { encodeBase64 } from "../../bridge/base64";
import {
  addPersonalSound,
  scopedAddSpaceSound,
  scopedUpdateSpaceSound,
  updatePersonalSound,
  SOUND_NAME_MAX_CHARS,
  SOUND_SOURCE_MAX_BYTES,
  soundboardPreviewSource,
  soundboardStopPreview,
  type PersonalSound,
  type SpaceSound,
} from "../../bridge/soundboardBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubDialog } from "../../shared/ui/overlay/HubDialog";
import { toast } from "../../shared/ui/overlay/toast";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubFileTrigger } from "../../shared/ui/primitive/HubFileTrigger";
import { HubLoading } from "../../shared/ui/primitive/HubLoading";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { loadPersonalSounds, loadSpacePack, soundboardFailure } from "./soundboardStore";
import {
  defaultTrim,
  moveTrimEdge,
  trimKeyTarget,
  trimmable,
  waveformPeaks,
  type TrimEdge,
  type TrimWindow,
} from "./trimModel";
import { encodeWav, sliceChannels, WAV_MAX_CHANNELS } from "./wavEncoder";
import { useSoundPlace, type SoundboardText } from "./useSoundboard";

/** How many bars the trim strip draws. */
const STRIP_BARS = 72;

type Phase = "idle" | "reading" | "decoding" | "ready" | "saving";

interface Source {
  /** The decoded samples, two channels at most. */
  channels: Float32Array[];
  sampleRate: number;
  durationMs: number;
  peaks: number[];
}

const graphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });

/** One visible grapheme that is an emoji (a flag and a keycap included). */
export function isSingleEmoji(value: string): boolean {
  const parts = [...graphemes.segment(value)];
  return parts.length === 1 && /\p{Extended_Pictographic}|\p{Regional_Indicator}|\u20e3/u.test(value);
}

/** A name a sound may take: not blank, at most `SOUND_NAME_MAX_CHARS` characters. */
export function validSoundName(value: string): boolean {
  const trimmed = value.trim();
  return trimmed.length > 0 && [...trimmed].length <= SOUND_NAME_MAX_CHARS;
}

/** The file's name without its extension, cut to the longest name. */
function nameFromFile(file: File): string {
  const base = file.name.replace(/\.[^.]+$/u, "").trim();
  return [...base].slice(0, SOUND_NAME_MAX_CHARS).join("");
}

async function decode(buffer: ArrayBuffer): Promise<Source> {
  const context = new AudioContext();
  try {
    const audio = await context.decodeAudioData(buffer);
    const count = Math.min(audio.numberOfChannels, WAV_MAX_CHANNELS);
    return {
      channels: Array.from({ length: count }, (_, index) => audio.getChannelData(index)),
      sampleRate: audio.sampleRate,
      durationMs: Math.round(audio.duration * 1000),
      peaks: waveformPeaks(audio.getChannelData(0), STRIP_BARS),
    };
  } finally {
    void context.close();
  }
}

/** The chosen window as a WAV, base64, and its length: what the host takes from 0 to its end. */
function trimmedClip(source: Source, trim: TrimWindow): { base64: string; lengthMs: number } {
  const wav = encodeWav(sliceChannels(source.channels, source.sampleRate, trim.startMs, trim.endMs), source.sampleRate);
  return { base64: encodeBase64(wav), lengthMs: trim.endMs - trim.startMs };
}

/** Where the dialog adds or edits: a Space's (a group's) shared pack, or the person's own
 * library ("My sounds"). */
export type SoundUploadTarget =
  | { kind: "space"; spaceId: string; sound: SpaceSound | null }
  | { kind: "personal"; sound: PersonalSound | null };

export function SoundUploadDialog(props: {
  spaceId: string;
  /** The sound to edit; `null` adds one. */
  sound: SpaceSound | null;
  onClose(): void;
} | { target: SoundUploadTarget; onClose(): void }) {
  const target: SoundUploadTarget = "target" in props
    ? props.target
    : { kind: "space", spaceId: props.spaceId, sound: props.sound };
  const { onClose } = props;
  const spaceId = target.kind === "space" ? target.spaceId : null;
  const sound = target.sound;
  const { messages } = useI18n();
  const text = messages.voice.soundboard;
  const adding = sound === null;
  const place = useSoundPlace(spaceId);
  const [phase, setPhase] = useState<Phase>(adding ? "idle" : "ready");
  const [source, setSource] = useState<Source | null>(null);
  const [trim, setTrim] = useState<TrimWindow>({ startMs: 0, endMs: 0 });
  const [name, setName] = useState(sound?.name ?? "");
  const [emoji, setEmoji] = useState(sound?.emoji ?? "");
  const [error, setError] = useState<string | null>(null);
  /** When the upload's preview ends; `null` while none plays. */
  const [previewUntil, setPreviewUntil] = useState<number | null>(null);
  useEffect(() => {
    if (previewUntil === null) return undefined;
    const timer = window.setTimeout(() => setPreviewUntil(null), Math.max(0, previewUntil - Date.now()));
    return () => window.clearTimeout(timer);
  }, [previewUntil]);
  // A preview stops with the dialog.
  const previewPlays = useRef(false);
  previewPlays.current = previewUntil !== null;
  useEffect(() => () => {
    if (previewPlays.current) void soundboardStopPreview().catch(() => undefined);
  }, []);
  const attempt = useRef(0);
  useEffect(() => () => {
    attempt.current += 1;
  }, []);

  const nameValid = validSoundName(name);
  const emojiValid = emoji.trim().length === 0 || isSingleEmoji(emoji.trim());
  const ready = phase === "ready" && nameValid && emojiValid && (!adding || source !== null);
  const busy = phase === "reading" || phase === "decoding" || phase === "saving";

  async function choose(files: FileList) {
    const file = files[0];
    if (file === undefined) return;
    const mine = ++attempt.current;
    setError(null);
    if (file.size > SOUND_SOURCE_MAX_BYTES) {
      setError(text.errorMessage("sound_clip_too_large"));
      return;
    }
    setSource(null);
    setPhase("reading");
    try {
      const buffer = await file.arrayBuffer();
      if (attempt.current !== mine) return;
      setPhase("decoding");
      const decoded = await decode(buffer);
      if (attempt.current !== mine) return;
      if (!trimmable(decoded.durationMs)) throw new Error("too short");
      setSource(decoded);
      setTrim(defaultTrim(decoded.durationMs));
      if (name.trim().length === 0) setName(nameFromFile(file));
      setPhase("ready");
    } catch {
      if (attempt.current !== mine) return;
      setError(text.errorMessage("sound_clip_invalid"));
      setPhase("idle");
    }
  }

  async function preview() {
    if (source === null) return;
    try {
      if (previewUntil !== null) {
        setPreviewUntil(null);
        await soundboardStopPreview();
        return;
      }
      const clip = trimmedClip(source, trim);
      const started = await soundboardPreviewSource(clip.base64, 0, clip.lengthMs);
      setPreviewUntil(Date.now() + started.durationMs);
    } catch (failure) {
      setError(text.errorMessage(soundboardFailure(failure).code));
    }
  }

  async function save() {
    if (!ready) return;
    setPhase("saving");
    setError(null);
    const chosenEmoji = emoji.trim().length === 0 ? null : emoji.trim();
    try {
      if (target.kind === "personal") {
        if (target.sound === null) {
          const clip = trimmedClip(source!, trim);
          await addPersonalSound({
            name: name.trim(),
            emoji: chosenEmoji,
            sourceBase64: clip.base64,
            trimStartMs: 0,
            trimEndMs: clip.lengthMs,
          });
        } else {
          await updatePersonalSound(target.sound.clipHash, name.trim(), chosenEmoji);
        }
      } else if (target.sound === null) {
        const clip = trimmedClip(source!, trim);
        await scopedAddSpaceSound({
          spaceId: target.spaceId,
          name: name.trim(),
          emoji: chosenEmoji,
          sourceBase64: clip.base64,
          trimStartMs: 0,
          trimEndMs: clip.lengthMs,
        });
      } else {
        await scopedUpdateSpaceSound(target.spaceId, target.sound.soundId, name.trim(), chosenEmoji);
      }
    } catch (failure) {
      setError(text.errorMessage(soundboardFailure(failure).code));
      setPhase("ready");
      return;
    }
    toast.show({ tone: "positive", title: adding ? text.added : text.saved, owner: "soundboard",
      dedupeKey: `space-sound-saved:${spaceId ?? "personal"}` });
    if (target.kind === "personal") void loadPersonalSounds();
    else void loadSpacePack(target.spaceId);
    onClose();
  }

  const step = phase === "reading" ? text.reading : phase === "decoding" ? text.decoding : phase === "saving" ? text.saving : null;

  return (
    <HubDialog open onClose={onClose} title={adding ? text.addTitle : text.editTitle}
      description={target.kind === "personal"
        ? (adding ? text.addingToPersonal : text.personalHint)
        : (adding ? text.addingTo(place.name) : text.sharedIn(place.name))}
      closeLabel={messages.common.close} size="md" dismissLocked={phase === "saving"} busy={busy}
      feedback={error === null ? null : <p role="alert">{error}</p>}
      footer={
        <>
          {adding && source !== null && (
            <HubButton variant="secondary" disabled={busy} pressed={previewUntil !== null}
              onClick={() => void preview()}>{previewUntil === null ? text.previewUpload : text.stopUpload}</HubButton>
          )}
          <HubButton variant="ghost" disabled={phase === "saving"} onClick={onClose}>{messages.common.cancel}</HubButton>
          <HubButton variant="primary" disabled={!ready} state={phase === "saving" ? "busy" : "idle"}
            onClick={() => void save()}>{text.save}</HubButton>
        </>
      }>
      <div className="sound-upload">
        {adding && (
          <div className="sound-upload-file">
            <HubFileTrigger label={source === null ? text.chooseFile : text.chooseOther} accept="audio/*"
              variant="secondary" size="sm" disabled={busy} onFiles={(files) => void choose(files)} />
            {step !== null && <HubLoading size="inline" label={step} step={step} />}
          </div>
        )}
        {adding && source !== null && (
          <TrimStrip source={source} trim={trim} disabled={busy} text={text}
            onChange={(edge, ms) => setTrim((current) => moveTrimEdge(current, edge, ms, source.durationMs))} />
        )}
        <HubField label={text.name} error={name.length > 0 && !nameValid ? text.nameInvalid : undefined}>
          <HubTextField value={name} placeholder={text.namePlaceholder} disabled={phase === "saving"}
            onChange={(event) => setName(event.target.value)} />
        </HubField>
        <HubField label={text.emoji} error={emojiValid ? undefined : text.emojiInvalid}>
          <HubTextField value={emoji} disabled={phase === "saving"} className="sound-upload-emoji"
            onChange={(event) => setEmoji(event.target.value)} />
        </HubField>
      </div>
    </HubDialog>
  );
}

/**
 * The file's loudness as bars, the kept window over them, and its two edges as sliders: drag an
 * edge, or focus it and use the arrows (Shift for whole seconds), Page Up and Down, Home and End.
 */
function TrimStrip({ source, trim, disabled, text, onChange }: {
  source: Source;
  trim: TrimWindow;
  disabled: boolean;
  text: SoundboardText;
  onChange(edge: TrimEdge, ms: number): void;
}) {
  const { localeTag } = useI18n();
  const strip = useRef<HTMLDivElement>(null);
  const total = Math.max(source.durationMs, 1);
  const percent = (ms: number) => `${(ms / total) * 100}%`;
  const seconds = (ms: number) =>
    new Intl.NumberFormat(localeTag, { minimumFractionDigits: 1, maximumFractionDigits: 1 }).format(ms / 1000);

  function msAt(clientX: number): number {
    const box = strip.current?.getBoundingClientRect();
    if (box === undefined || box.width === 0) return 0;
    const fraction = (clientX - box.left) / box.width;
    const rtl = getComputedStyle(strip.current!).direction === "rtl";
    return (rtl ? 1 - fraction : fraction) * total;
  }

  function drag(edge: TrimEdge) {
    return {
      onPointerDown(event: PointerEvent<HTMLDivElement>) {
        if (disabled || event.button !== 0) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        event.currentTarget.focus();
      },
      onPointerMove(event: PointerEvent<HTMLDivElement>) {
        if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
        onChange(edge, msAt(event.clientX));
      },
      onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
        if (disabled) return;
        const target = trimKeyTarget(trim, edge, event.key, event.shiftKey, source.durationMs);
        if (target === null) return;
        event.preventDefault();
        onChange(edge, target);
      },
    };
  }

  const handle = (edge: TrimEdge) => {
    const value = edge === "start" ? trim.startMs : trim.endMs;
    return (
      <div role="slider" tabIndex={disabled ? -1 : 0} className="sound-trim-handle" data-edge={edge}
        aria-label={edge === "start" ? text.trimStart : text.trimEnd}
        aria-valuemin={0} aria-valuemax={source.durationMs} aria-valuenow={value}
        aria-valuetext={text.seconds(seconds(value))} aria-disabled={disabled || undefined}
        style={{ insetInlineStart: percent(value) }} {...drag(edge)} />
    );
  };

  return (
    <div className="sound-trim" role="group" aria-label={text.trim}>
      <div ref={strip} className="sound-trim-strip">
        <div className="sound-trim-bars" aria-hidden="true">
          {source.peaks.map((peak, index) => (
            <i key={index} style={{ blockSize: `${Math.max(peak, 0.04) * 100}%` }} />
          ))}
        </div>
        <div className="sound-trim-window" aria-hidden="true"
          style={{ insetInlineStart: percent(trim.startMs), inlineSize: percent(trim.endMs - trim.startMs) }} />
        {handle("start")}
        {handle("end")}
      </div>
      <p className="sound-trim-readout">{text.selection(seconds(trim.endMs - trim.startMs))}</p>
    </div>
  );
}
