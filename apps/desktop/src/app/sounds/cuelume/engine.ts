// The engine (cuelume 0.2.4, MIT, (c) 2026 Daniel Belyi; see `recipes.ts`): synthesizes each cue
// live with Web Audio. No audio files. Every cue carries a gentle envelope instead of a hard
// transient, and every cue rings faintly into one shared room, so it sounds placed in a space
// rather than inside the head. Each layer swells in along a straight line and dies away
// exponentially: a straight swell is heard from its first moment, an exponential one stays silent
// for most of its length and then jumps in, heard as a late second hit.
//
// Adapted from cuelume: it renders on the context it is handed instead of keeping one running
// context of its own, and tells the caller when the sound ends. That is the point of vendoring
// it. cuelume never suspends its context, and a running one renders silence for as long as it
// lives: measured in Edge 154 (the WebView2 engine) over 30 s after one cue, it cost 0.27 to
// 0.30 s of CPU more than a page with no context (about 1% of a core, spread over the renderer
// and the audio service), 100 device callbacks and 340 render quanta a second, none once
// suspended. So the app hands the engine the notification player's context, which suspends after
// the last sound and wakes for the next (`notificationSounds.ts`).

import type { CueName, Emphasis, NoiseLayer, SoundLayer, ToneLayer, Variation } from "./recipes";
import { arrangement, layerFactors, shapeFor, type Direction, type Shape } from "./shape";
import { THEMES, type ThemeName } from "./themes";

/** The part of the Web Audio context the engine uses; `SoundContext` and a real context fit it. */
export type CueContext = Pick<
  AudioContext,
  | "createBiquadFilter"
  | "createBuffer"
  | "createBufferSource"
  | "createConvolver"
  | "createDynamicsCompressor"
  | "createGain"
  | "createOscillator"
  | "currentTime"
  | "destination"
  | "sampleRate"
>;

export interface CueOptions {
  /** The material to play in. */
  theme: ThemeName;
  emphasis: Emphasis;
  /** Which way the interaction moved, for the cues that bend to it. */
  direction?: Direction;
  /** The level, 1 being cuelume's own default. */
  volume: number;
}

export interface CueEngine {
  /**
   * Schedules `cue` on `context` from its current time. Returns when the sound has ended, room
   * tail included, in context seconds: the caller keeps the context awake until then.
   */
  render(context: CueContext, cue: CueName, options: CueOptions): number;
}

const SOURCE_STOP_PADDING = 0.05;
const CLEANUP_MARGIN = 0.05;
const OUTPUT_GAIN = 4;
/** Seconds of shared noise. Noise layers loop it from a random point, so none is made per play. */
const NOISE_SECONDS = 2;

/** Holds `param` at `from`, then glides it toward the layer's `glideTo`, if any. */
function glide(param: AudioParam, from: number, layer: SoundLayer, startTime: number): void {
  param.setValueAtTime(from, startTime);
  if (layer.glideTo === undefined) return;
  param.exponentialRampToValueAtTime(
    layer.glideTo,
    startTime + (layer.glideTime ?? layer.attack + layer.decay),
  );
}

/** Swells `param` to the layer's peak along a straight line, then lets it die away. */
function envelope(param: AudioParam, layer: SoundLayer, startTime: number): void {
  param.setValueAtTime(0, startTime);
  param.linearRampToValueAtTime(layer.peak, startTime + layer.attack);
  param.exponentialRampToValueAtTime(0.0001, startTime + layer.attack + layer.decay);
}

function renderTone(
  context: CueContext,
  destination: AudioNode,
  layer: ToneLayer,
  startTime: number,
): void {
  const oscillator = context.createOscillator();
  oscillator.type = layer.waveform;
  glide(oscillator.frequency, layer.frequency, layer, startTime);
  const gain = context.createGain();
  envelope(gain.gain, layer, startTime);
  oscillator.connect(gain).connect(destination);
  oscillator.start(startTime);
  oscillator.stop(startTime + layer.attack + layer.decay + SOURCE_STOP_PADDING);
}

function renderNoise(
  context: CueContext,
  destination: AudioNode,
  noise: AudioBuffer,
  layer: NoiseLayer,
  startTime: number,
): void {
  const duration = layer.attack + layer.decay + SOURCE_STOP_PADDING;
  const source = context.createBufferSource();
  source.buffer = noise;
  source.loop = true;
  const filter = context.createBiquadFilter();
  filter.type = layer.filterType;
  glide(filter.frequency, layer.filterFrequency, layer, startTime);
  if (layer.filterQ !== undefined) filter.Q.value = layer.filterQ;
  const gain = context.createGain();
  envelope(gain.gain, layer, startTime);
  source.connect(filter).connect(gain).connect(destination);
  // A different stretch of the same noise every time.
  source.start(startTime, Math.random() * NOISE_SECONDS);
  source.stop(startTime + duration);
}

/** How long a layer's sources run. */
function sourceEnd(layers: readonly SoundLayer[]): number {
  return Math.max(...layers.map((layer) => layer.attack + layer.decay + SOURCE_STOP_PADDING));
}

/**
 * The shared room: a short, dense burst of reflections that dies away over ROOM_SECONDS.
 * Reflections within the first 80 ms or so are what move a sound out of the listener's head; a
 * longer tail only adds distance. Its two channels are independent noise, so the room is wide
 * while the sound itself stays centred.
 */
const ROOM_SECONDS = 0.25;
/** The gap before the first reflection: a small room's nearest wall. */
const ROOM_PREDELAY = 0.008;
/** Reflections are low-passed here: walls swallow the highs first. */
const ROOM_LOWPASS = 3500;
/** Lowpass Q in dB that gives a flat, unresonant corner. Web Audio reads a lowpass Q in dB. */
const FLAT_Q = -3;
/** How much of every cue reaches the room: about 22 dB down, faint enough to feel, not hear. */
const ROOM_SEND = 0.08;
/** 60 dB of decay, the conventional end of a room's tail. */
const ROOM_DECAY_DB = 60;

/** What one context holds for the engine: built once, on the context's first cue. */
interface Graph {
  /** Where every cue's master gain connects: a gain and a limiter into the destination. */
  output: GainNode;
  /** The room every cue sends a faint copy into. */
  room: BiquadFilterNode;
  noise: AudioBuffer;
  /**
   * Each cue's latest voice. A cue plays one voice at a time, like one key under one finger:
   * playing it again releases the last play instead of stacking on it. Other cues ring on.
   */
  voices: Map<CueName, GainNode>;
}

function buildNoise(context: CueContext): AudioBuffer {
  const length = Math.max(1, Math.floor(NOISE_SECONDS * context.sampleRate));
  const noise = context.createBuffer(1, length, context.sampleRate);
  const data = noise.getChannelData(0);
  for (let index = 0; index < length; index += 1) data[index] = 2 * Math.random() - 1;
  return noise;
}

/** Builds the room once, feeding `output`; returns the node sends connect to. */
function buildRoom(context: CueContext, output: AudioNode): BiquadFilterNode {
  const rate = context.sampleRate;
  const length = Math.max(1, Math.floor(ROOM_SECONDS * rate));
  const impulse = context.createBuffer(2, length, rate);
  // Amplitude falls by ROOM_DECAY_DB over the length of the room.
  const fall = (ROOM_DECAY_DB / 20) * Math.LN10;
  for (let channel = 0; channel < 2; channel += 1) {
    const data = impulse.getChannelData(channel);
    let energy = 0;
    for (let index = 0; index < data.length; index += 1) {
      const t = index / rate;
      data[index] =
        t < ROOM_PREDELAY ? 0 : (2 * Math.random() - 1) * Math.exp((-fall * t) / ROOM_SECONDS);
      energy += data[index] * data[index];
    }
    // Unit energy: a send's gain is then the room's level against the dry sound.
    const scale = energy > 0 ? 1 / Math.sqrt(energy) : 0;
    for (let index = 0; index < data.length; index += 1) data[index] *= scale;
  }
  const convolver = context.createConvolver();
  convolver.normalize = false;
  convolver.buffer = impulse;
  const walls = context.createBiquadFilter();
  walls.type = "lowpass";
  walls.frequency.value = ROOM_LOWPASS;
  walls.Q.value = FLAT_Q;
  walls.connect(convolver).connect(output);
  return walls;
}

function buildGraph(context: CueContext): Graph {
  const output = context.createGain();
  output.gain.value = OUTPUT_GAIN;
  const limiter = context.createDynamicsCompressor();
  limiter.threshold.value = -8;
  limiter.knee.value = 6;
  limiter.ratio.value = 12;
  limiter.attack.value = 0.002;
  limiter.release.value = 0.08;
  output.connect(limiter).connect(context.destination);
  const room = buildRoom(context, output);
  return { output, room, noise: buildNoise(context), voices: new Map() };
}

const nudge = (amount: number) => 1 + (Math.random() * 2 - 1) * amount;

/** One strike: how far its pitch and force differ from the recipe's. */
interface Strike {
  pitch: number;
  force: number;
}

const STEADY_STRIKE: Strike = { pitch: 1, force: 1 };
/** Within one strike, each layer's ring length moves by up to this: the same object, hit anew. */
const DECAY_JITTER = 0.1;
/** And each tone's pitch by up to this, about 9 cents: an object's modes never repeat exactly. */
const MODE_JITTER = 0.005;
/** How long a cue's last play takes to fade when the same cue plays again, in seconds. */
const RELEASE_TIME = 0.08;

/**
 * A copy of `layer` bent by the play's shape and its strike. A cue with `vary` also moves each
 * layer's ring and tone a little on its own, so no two plays match; one without plays exactly. A
 * harder strike raises a noise layer's filter with its level: louder is brighter. A reversed
 * sweep starts where it would have ended.
 */
function shaped(
  layer: SoundLayer,
  shape: Shape,
  strike: Strike,
  vary: Variation | undefined,
): SoundLayer {
  const factors = layerFactors(layer, shape);
  const tune = layer.kind === "tone" ? (vary ? nudge(MODE_JITTER) : 1) : strike.force;
  const pitch = factors.pitch * strike.pitch * tune;
  const peak = layer.peak * factors.gain * strike.force;
  const decay = layer.decay * factors.length * (vary ? nudge(DECAY_JITTER) : 1);
  const start = layer.kind === "tone" ? layer.frequency : layer.filterFrequency;
  const reversed = shape.sweep < 0 && layer.glideTo !== undefined;
  const [from, to]: [number, number | undefined] = reversed
    ? [layer.glideTo!, start]
    : [start, layer.glideTo];
  const glideTo = to === undefined ? undefined : to * pitch;
  return layer.kind === "tone"
    ? { ...layer, frequency: from * pitch, glideTo, peak, decay }
    : { ...layer, filterFrequency: from * pitch, glideTo, peak, decay };
}

/**
 * `now` is milliseconds on a monotonic clock, for the cadence of repeated cues; tests pass their
 * own.
 */
export function createCueEngine(now: () => number = () => performance.now()): CueEngine {
  const graphs = new WeakMap<CueContext, Graph>();
  /** When each cue last played, for cadence: a quick repeat is lighter. */
  const lastPlayedAt = new Map<CueName, number>();

  function graphOf(context: CueContext): Graph {
    let graph = graphs.get(context);
    if (graph === undefined) {
      graph = buildGraph(context);
      graphs.set(context, graph);
    }
    return graph;
  }

  function sinceLastPlay(cue: CueName): number {
    const at = now();
    const since = at - (lastPlayedAt.get(cue) ?? Number.NEGATIVE_INFINITY);
    lastPlayedAt.set(cue, at);
    return since;
  }

  return {
    render(context, cue, options) {
      const recipe = THEMES[options.theme][cue];
      const shape = shapeFor(cue, options.direction, options.emphasis, sinceLastPlay(cue));
      const graph = graphOf(context);
      const start = context.currentTime;
      const master = context.createGain();
      master.gain.value = recipe.masterGain * options.volume;
      master.connect(graph.output);
      const send = context.createGain();
      send.gain.value = ROOM_SEND * (recipe.room ?? 1);
      master.connect(send).connect(graph.room);
      const last = graph.voices.get(cue);
      if (last !== undefined) {
        last.gain.setValueAtTime(last.gain.value, start);
        last.gain.exponentialRampToValueAtTime(0.0001, start + RELEASE_TIME);
      }
      graph.voices.set(cue, master);
      const { vary } = recipe;
      const strike = vary
        ? { pitch: nudge(vary.pitch), force: nudge(vary.level) }
        : STEADY_STRIKE;
      const layers = arrangement(recipe.layers, options.emphasis).map((layer) =>
        shaped(layer, shape, strike, vary),
      );
      for (const layer of layers) {
        if (layer.kind === "tone") renderTone(context, master, layer, start);
        else renderNoise(context, master, graph.noise, layer, start);
      }
      // The room rings on by itself once the last source has fed it.
      const ends = sourceEnd(layers);
      setTimeout(
        () => {
          if (graph.voices.get(cue) === master) graph.voices.delete(cue);
          master.disconnect();
          send.disconnect();
        },
        (ends + CLEANUP_MARGIN) * 1000,
      );
      return start + ends + ROOM_SECONDS;
    },
  };
}
