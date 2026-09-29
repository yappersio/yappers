// The notification sounds' player (plan slice T5): renders a palette's score (`soundPalettes.ts`)
// with Web Audio -- oscillators for the notes, band-passed noise for the clicks, a gain envelope on
// each -- into one context shared by every sound. Nothing is loaded or decoded. The look's
// experience picks the palette, the volume (0 to 100) scales every peak on a squared curve (a
// perceptual one: half the slider is far more than half the loudness), and a quiet limiter keeps a
// dense score from clipping.
//
// A browser starts an audio context suspended until the user has interacted with the page, so the
// context is created (`prime`) on the first key or pointer press of the session, and resumed
// whenever a sound finds it suspended. Later sounds then play with the window hidden to the tray.

import type { ExperienceId } from "../../shared/theme/experiences";
import {
  SOUND_PALETTES,
  type SoundKind,
  type SoundVoice,
  type Tick,
  type Tone,
} from "./soundPalettes";

/** The part of the Web Audio context the player uses; tests pass a fake. */
export type SoundContext = Pick<
  AudioContext,
  | "createBiquadFilter"
  | "createBuffer"
  | "createBufferSource"
  | "createDynamicsCompressor"
  | "createGain"
  | "createOscillator"
  | "currentTime"
  | "destination"
  | "resume"
  | "sampleRate"
  | "state"
>;

export interface SoundPlayer {
  /** Schedules the `kind` sound of `experience`'s palette at `volume` (0-100); false if none sounds. */
  play(kind: SoundKind, experience: ExperienceId, volume: number): boolean;
  /** Creates the audio context and wakes it; call it from a user gesture, which audio needs. */
  prime(): void;
}

/** A moment after each note's end, so a scheduled stop never cuts its tail. */
const STOP_MARGIN = 0.03;
const DEFAULT_ATTACK = 0.002;
const SILENCE = 0.0001;
const NOISE_SECONDS = 0.25;
/** A little ahead of `currentTime`, so the first note is scheduled rather than late. */
const LEAD_IN = 0.01;

/** The gain a volume stands for (0 to 100, squared). */
export function volumeLevel(volume: number): number {
  const clamped = Math.min(100, Math.max(0, Number.isFinite(volume) ? volume : 0));
  return (clamped / 100) ** 2;
}

function browserContext(): SoundContext | null {
  if (typeof window === "undefined" || typeof window.AudioContext !== "function") return null;
  try {
    return new window.AudioContext();
  } catch {
    return null;
  }
}

export function createSoundPlayer(
  createContext: () => SoundContext | null = browserContext,
): SoundPlayer {
  let context: SoundContext | null = null;
  let output: GainNode | null = null;
  let noise: AudioBuffer | null = null;

  function ensure(): { context: SoundContext; output: GainNode; noise: AudioBuffer } | null {
    if (context === null) {
      const created = createContext();
      if (created === null) return null;
      const limiter = created.createDynamicsCompressor();
      limiter.threshold.value = -14;
      limiter.ratio.value = 6;
      limiter.attack.value = 0.003;
      limiter.release.value = 0.12;
      limiter.connect(created.destination);
      const master = created.createGain();
      master.connect(limiter);
      const length = Math.ceil(created.sampleRate * NOISE_SECONDS);
      const buffer = created.createBuffer(1, length, created.sampleRate);
      const samples = buffer.getChannelData(0);
      for (let index = 0; index < samples.length; index += 1) {
        samples[index] = Math.random() * 2 - 1;
      }
      context = created;
      output = master;
      noise = buffer;
    }
    if (context.state === "suspended") void context.resume().catch(() => undefined);
    return output === null || noise === null ? null : { context, output, noise };
  }

  return {
    play(kind, experience, volume) {
      const level = volumeLevel(volume);
      if (level <= 0) return false;
      const ready = ensure();
      if (ready === null) return false;
      const start = ready.context.currentTime + LEAD_IN;
      ready.output.gain.setValueAtTime(level, start);
      for (const voice of SOUND_PALETTES[experience][kind]) {
        schedule(ready.context, ready.output, voice, start, ready.noise);
      }
      return true;
    },
    prime() {
      void ensure();
    },
  };
}

/** The one player every sound of the app goes through, so its audio context is created once. */
export const soundPlayer: SoundPlayer = createSoundPlayer();

function schedule(
  context: SoundContext,
  output: AudioNode,
  voice: SoundVoice,
  start: number,
  noise: AudioBuffer,
): void {
  if (voice.kind === "tick") scheduleTick(context, output, voice, start, noise);
  else scheduleTone(context, output, voice, start);
}

/** A gain node that rises to `peak` over `attack` seconds and dies away exponentially by `dur`. */
function envelope(
  context: SoundContext,
  peak: number,
  at: number,
  attack: number,
  dur: number,
): GainNode {
  const gain = context.createGain();
  gain.gain.setValueAtTime(SILENCE, at);
  gain.gain.linearRampToValueAtTime(peak, at + Math.min(attack, dur / 2));
  gain.gain.exponentialRampToValueAtTime(SILENCE, at + dur);
  return gain;
}

function scheduleTone(context: SoundContext, output: AudioNode, tone: Tone, start: number): void {
  const at = start + tone.at;
  const shape = envelope(context, tone.peak, at, tone.attack ?? DEFAULT_ATTACK, tone.dur);
  shape.connect(output);
  let head: AudioNode = shape;
  if (tone.lowpass !== undefined) {
    const filter = context.createBiquadFilter();
    filter.type = "lowpass";
    filter.frequency.value = tone.lowpass;
    filter.connect(shape);
    head = filter;
  }
  oscillator(context, head, tone.wave, tone.freq, tone.glideTo, at, tone.dur);
  if (tone.partial !== undefined) {
    const partial = context.createGain();
    partial.gain.value = tone.partial;
    partial.connect(head);
    oscillator(
      context,
      partial,
      "sine",
      tone.freq * 2,
      tone.glideTo === undefined ? undefined : tone.glideTo * 2,
      at,
      tone.dur,
    );
  }
}

function oscillator(
  context: SoundContext,
  into: AudioNode,
  wave: Tone["wave"],
  freq: number,
  glideTo: number | undefined,
  at: number,
  dur: number,
): void {
  const source = context.createOscillator();
  source.type = wave;
  source.frequency.setValueAtTime(freq, at);
  if (glideTo !== undefined) source.frequency.exponentialRampToValueAtTime(glideTo, at + dur);
  source.connect(into);
  source.start(at);
  source.stop(at + dur + STOP_MARGIN);
}

function scheduleTick(
  context: SoundContext,
  output: AudioNode,
  tick: Tick,
  start: number,
  noise: AudioBuffer,
): void {
  const at = start + tick.at;
  const source = context.createBufferSource();
  source.buffer = noise;
  const band = context.createBiquadFilter();
  band.type = "bandpass";
  band.frequency.value = tick.band;
  band.Q.value = 1.4;
  const shape = envelope(context, tick.peak, at, 0.0015, tick.dur);
  source.connect(band);
  band.connect(shape);
  shape.connect(output);
  source.start(at);
  source.stop(at + tick.dur + STOP_MARGIN);
}

/** A sound louder in the reader's attention wins over a quieter one played just before it. */
const PRIORITY: Readonly<Record<SoundKind, number>> = {
  mention: 5,
  direct: 4,
  friendRequest: 3,
  message: 2,
  voiceJoin: 1,
  voiceLeave: 1,
};

/** A sound that is not more important than the one just played is dropped for this long. */
export const SOUND_COOLDOWN_MS = 250;

export interface NotificationSounds {
  play(kind: SoundKind): void;
}

export interface NotificationSoundsDeps {
  player: SoundPlayer;
  /** The volume to play at (0 to 100), read when a sound plays. */
  volume(): number;
  /** The look's experience, read when a sound plays. */
  experience(): ExperienceId;
  now(): number;
}

/**
 * Plays notification sounds in the look's palette. Several pieces of news in one moment (three
 * channels updated by one batch of events) make one sound, the most important: a sound that is
 * not more important than the one played a moment ago is dropped.
 */
export function createNotificationSounds(deps: NotificationSoundsDeps): NotificationSounds {
  let last: { kind: SoundKind; at: number } | null = null;
  return {
    play(kind) {
      const now = deps.now();
      const settling = last !== null && now - last.at < SOUND_COOLDOWN_MS;
      if (last !== null && settling && PRIORITY[kind] <= PRIORITY[last.kind]) return;
      if (deps.player.play(kind, deps.experience(), deps.volume())) last = { kind, at: now };
    },
  };
}

/**
 * Calls `prime` once, on the first key or pointer press: browsers start audio only after the user
 * has interacted with the page. Returns the removal of the listeners.
 */
export function installAudioPriming(
  target: Pick<Document, "addEventListener" | "removeEventListener">,
  prime: () => void,
): () => void {
  const events = ["pointerdown", "keydown"] as const;
  const remove = () => {
    for (const event of events) target.removeEventListener(event, onGesture, true);
  };
  function onGesture() {
    remove();
    prime();
  }
  for (const event of events) target.addEventListener(event, onGesture, true);
  return remove;
}
