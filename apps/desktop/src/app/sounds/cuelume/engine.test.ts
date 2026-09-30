import { afterEach, describe, expect, it, vi } from "vitest";

import { createCueEngine, type CueContext, type CueOptions } from "./engine";
import type { CueName, Emphasis, SoundLayer } from "./recipes";
import { THEMES, type ThemeName } from "./themes";

interface Param {
  value: number;
  setValueAtTime: ReturnType<typeof vi.fn>;
  linearRampToValueAtTime: ReturnType<typeof vi.fn>;
  exponentialRampToValueAtTime: ReturnType<typeof vi.fn>;
}

function param(value = 0): Param {
  return {
    value,
    setValueAtTime: vi.fn(),
    linearRampToValueAtTime: vi.fn(),
    exponentialRampToValueAtTime: vi.fn(),
  };
}

/** A node whose `connect` hands back its target, as Web Audio's does, so chains work. */
const node = () => ({ connect: vi.fn((next: unknown) => next), disconnect: vi.fn() });

function fakeContext() {
  const gains: { gain: Param; connect: ReturnType<typeof vi.fn>; disconnect: ReturnType<typeof vi.fn> }[] = [];
  const oscillators: { type: string; frequency: Param; start: ReturnType<typeof vi.fn>; stop: ReturnType<typeof vi.fn> }[] = [];
  const sources: { start: ReturnType<typeof vi.fn>; stop: ReturnType<typeof vi.fn> }[] = [];
  const convolvers: object[] = [];
  const limiters: object[] = [];
  const raw = {
    currentTime: 2,
    sampleRate: 8_000,
    destination: node(),
    createGain: () => {
      const gain = { ...node(), gain: param(1) };
      gains.push(gain);
      return gain;
    },
    createOscillator: () => {
      const oscillator = { ...node(), type: "sine", frequency: param(), start: vi.fn(), stop: vi.fn() };
      oscillators.push(oscillator);
      return oscillator;
    },
    createBiquadFilter: () => ({ ...node(), type: "lowpass", frequency: param(), Q: param() }),
    createBufferSource: () => {
      const source = { ...node(), buffer: null, loop: false, start: vi.fn(), stop: vi.fn() };
      sources.push(source);
      return source;
    },
    createBuffer: (_channels: number, length: number) => ({ getChannelData: () => new Float32Array(length) }),
    createConvolver: () => {
      const convolver = { ...node(), normalize: true, buffer: null };
      convolvers.push(convolver);
      return convolver;
    },
    createDynamicsCompressor: () => {
      const limiter = {
        ...node(),
        threshold: param(),
        knee: param(),
        ratio: param(),
        attack: param(),
        release: param(),
      };
      limiters.push(limiter);
      return limiter;
    },
  };
  return { context: raw as unknown as CueContext, raw, gains, oscillators, sources, convolvers, limiters };
}

const options = (overrides: Partial<CueOptions> = {}): CueOptions => ({
  theme: "default",
  emphasis: "normal",
  volume: 1,
  ...overrides,
});

const CUES = Object.keys(THEMES.default) as CueName[];
const EMPHASES: Emphasis[] = ["subtle", "normal", "strong"];

/** How many sources a play started: one per layer that played. */
function layersPlayed(theme: ThemeName, cue: CueName, emphasis: Emphasis): number {
  const fake = fakeContext();
  createCueEngine().render(fake.context, cue, options({ theme, emphasis }));
  return fake.oscillators.length + fake.sources.length;
}

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("the recipes", () => {
  it("cover every cue in every theme, with well-formed layers in the register the palette keeps", () => {
    for (const [name, theme] of Object.entries(THEMES)) {
      expect(Object.keys(theme).sort(), name).toEqual([...CUES].sort());
      for (const cue of CUES) {
        const recipe = theme[cue];
        expect(recipe.masterGain, `${name} ${cue}`).toBeGreaterThan(0);
        expect(recipe.masterGain, `${name} ${cue}`).toBeLessThanOrEqual(1);
        expect(recipe.layers.length, `${name} ${cue}`).toBeGreaterThan(0);
        for (const layer of recipe.layers) {
          const where = `${name} ${cue}`;
          expect(layer.attack, where).toBeGreaterThan(0);
          expect(layer.decay, where).toBeGreaterThan(0);
          expect(layer.attack + layer.decay, where).toBeLessThan(1);
          expect(layer.peak, where).toBeGreaterThan(0);
          expect(layer.peak, where).toBeLessThanOrEqual(0.5);
          const centre = layer.kind === "tone" ? layer.frequency : layer.filterFrequency;
          expect(centre, where).toBeGreaterThan(50);
          expect(centre, where).toBeLessThanOrEqual(6_000);
          if (layer.glideTo !== undefined) expect(layer.glideTo, where).toBeGreaterThan(50);
        }
      }
    }
  });

  it("arrange every cue for three emphases: subtle strips ornament, strong adds a layer of its own", () => {
    for (const theme of Object.keys(THEMES) as ThemeName[]) {
      for (const cue of CUES) {
        const subtle = layersPlayed(theme, cue, "subtle");
        const normal = layersPlayed(theme, cue, "normal");
        const strong = layersPlayed(theme, cue, "strong");
        expect(subtle, `${theme} ${cue}`).toBeGreaterThan(0);
        expect(subtle, `${theme} ${cue}`).toBeLessThanOrEqual(normal);
        expect(normal, `${theme} ${cue}`).toBeLessThanOrEqual(strong);
        expect(strong, `${theme} ${cue}`).toBeGreaterThan(subtle);
      }
    }
  });
});

describe("rendering a cue", () => {
  it("starts every layer of the arrangement from the context's current time and stops it", () => {
    const fake = fakeContext();
    const layers = THEMES.default.toggle.layers.filter((layer: SoundLayer) => layer.from !== "strong");
    createCueEngine().render(fake.context, "toggle", options({ emphasis: "normal" }));
    expect(fake.oscillators.length + fake.sources.length).toBe(layers.length);
    for (const oscillator of fake.oscillators) {
      expect(oscillator.start).toHaveBeenCalledWith(2);
      expect(oscillator.stop.mock.calls[0]?.[0]).toBeGreaterThan(2);
    }
    for (const source of fake.sources) expect(source.start.mock.calls[0]?.[0]).toBe(2);
  });

  it("returns when the sound has ended, its room tail included", () => {
    const fake = fakeContext();
    const engine = createCueEngine();
    const short = engine.render(fake.context, "toggle", options());
    const long = engine.render(fake.context, "success", options());
    expect(short).toBeGreaterThan(2 + 0.25);
    expect(long).toBeGreaterThan(short);
  });

  it("builds its output, limiter and room once per context and reuses them", () => {
    const fake = fakeContext();
    const engine = createCueEngine();
    engine.render(fake.context, "open", options());
    engine.render(fake.context, "close", options());
    expect(fake.convolvers).toHaveLength(1);
    expect(fake.limiters).toHaveLength(1);
    const other = fakeContext();
    engine.render(other.context, "open", options());
    expect(other.convolvers).toHaveLength(1);
  });

  it("scales the cue's master gain by the theme's level and the volume", () => {
    const fake = fakeContext();
    createCueEngine().render(fake.context, "toggle", options({ volume: 0.5 }));
    const levels = fake.gains.map((gain) => gain.gain.value);
    expect(levels).toContain(THEMES.default.toggle.masterGain * 0.5);
  });

  it("sends a faint copy to the room, more for a result that lands", () => {
    const send = (cue: CueName) => {
      const fake = fakeContext();
      createCueEngine().render(fake.context, cue, options());
      return fake.gains.map((gain) => gain.gain.value);
    };
    expect(send("toggle")).toContain(0.08);
    expect(send("success")).toContain(0.16);
  });

  it("plays a cue as one voice: playing it again releases the last play, other cues ring on", () => {
    const fake = fakeContext();
    const engine = createCueEngine();
    engine.render(fake.context, "toggle", options());
    // The output gain comes first, then the cue's master.
    const firstMaster = fake.gains[1]!;
    engine.render(fake.context, "open", options());
    expect(firstMaster.gain.exponentialRampToValueAtTime).not.toHaveBeenCalled();
    engine.render(fake.context, "toggle", options());
    expect(firstMaster.gain.exponentialRampToValueAtTime).toHaveBeenCalledWith(0.0001, 2 + 0.08);
  });

  it("disconnects a cue's nodes once it has ended", () => {
    vi.useFakeTimers();
    const fake = fakeContext();
    createCueEngine().render(fake.context, "toggle", options());
    const master = fake.gains[1]!;
    expect(master.disconnect).not.toHaveBeenCalled();
    vi.advanceTimersByTime(5_000);
    expect(master.disconnect).toHaveBeenCalledTimes(1);
  });
});

describe("bending a cue to the way it went", () => {
  it("raises a select forward and lowers it back, about 5% each way", () => {
    const glideOf = (direction: "forward" | "back") => {
      const fake = fakeContext();
      createCueEngine().render(fake.context, "select", options({ emphasis: "subtle", direction }));
      return fake.oscillators[0]!.frequency.exponentialRampToValueAtTime.mock.calls[0]![0] as number;
    };
    const forward = glideOf("forward");
    const back = glideOf("back");
    expect(forward / back).toBeCloseTo(1.05 / 0.95, 6);
  });

  it("plays a toggle back with its glide reversed: it starts low and rises where it fell", () => {
    const startOf = (direction: "forward" | "back") => {
      const fake = fakeContext();
      createCueEngine().render(fake.context, "toggle", options({ direction }));
      const knock = fake.oscillators[0]!;
      return {
        from: knock.frequency.setValueAtTime.mock.calls[0]![0] as number,
        to: knock.frequency.exponentialRampToValueAtTime.mock.calls[0]![0] as number,
      };
    };
    const forward = startOf("forward");
    const back = startOf("back");
    expect(forward.from).toBeGreaterThan(forward.to);
    expect(back.from).toBeLessThan(back.to);
  });

  it("lightens a quick repeat of the same cue and not a slow one", () => {
    vi.spyOn(Math, "random").mockReturnValue(0.5);
    const peakAfter = (gap: number | null) => {
      let at = 1_000;
      const engine = createCueEngine(() => at);
      if (gap !== null) {
        engine.render(fakeContext().context, "tap", options());
        at += gap;
      }
      const fake = fakeContext();
      engine.render(fake.context, "tap", options());
      // The first tone layer's envelope: it swells to its peak.
      return fake.gains.find((gain) => gain.gain.linearRampToValueAtTime.mock.calls.length > 0)!.gain
        .linearRampToValueAtTime.mock.calls[0]![0] as number;
    };
    const alone = peakAfter(null);
    expect(peakAfter(30)).toBeLessThan(alone);
    expect(peakAfter(1_000)).toBeCloseTo(alone, 9);
  });

  it("leaves a play with no direction as the recipe wrote it", () => {
    vi.spyOn(Math, "random").mockReturnValue(0.5);
    const fake = fakeContext();
    createCueEngine().render(fake.context, "select", options({ emphasis: "normal" }));
    const knock = THEMES.default.select.layers.find((layer) => layer.kind === "tone" && layer.from === undefined)!;
    expect(fake.oscillators[0]!.frequency.exponentialRampToValueAtTime.mock.calls[0]![0]).toBeCloseTo(
      knock.glideTo!,
      9,
    );
  });
});
