import { describe, expect, it, vi } from "vitest";

import { EXPERIENCE_IDS } from "../../shared/theme/experiences";
import {
  CLOCK_CHECK_MS,
  SOUND_COOLDOWN_MS,
  SUSPEND_GRACE_MS,
  createNotificationSounds,
  createSoundPlayer,
  installAudioPriming,
  volumeLevel,
  type SoundContext,
  type SoundPlayer,
  type SoundTimers,
} from "./notificationSounds";
import { SOUND_KINDS, SOUND_PALETTES, type SoundKind, type SoundVoice } from "./soundPalettes";

/** How long a score runs, in seconds: its last voice's end. */
function scoreLength(voices: readonly SoundVoice[]): number {
  return voices.reduce((end, voice) => Math.max(end, voice.at + voice.dur), 0);
}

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

function fakeContext(state: "running" | "suspended" | "interrupted" = "running") {
  const oscillators: { type: string; frequency: Param; start: ReturnType<typeof vi.fn>; stop: ReturnType<typeof vi.fn> }[] = [];
  const sources: { start: ReturnType<typeof vi.fn> }[] = [];
  const gains: { gain: Param }[] = [];
  const filters: { type: string }[] = [];
  const node = () => ({ connect: vi.fn() });
  const context = {
    currentTime: 2,
    sampleRate: 8_000,
    state,
    destination: node(),
    resume: vi.fn(() => Promise.resolve()),
    suspend: vi.fn(() => Promise.resolve()),
    createDynamicsCompressor: () => ({
      ...node(),
      threshold: param(),
      ratio: param(),
      attack: param(),
      release: param(),
    }),
    createGain: () => {
      const gain = { ...node(), gain: param(1) };
      gains.push(gain);
      return gain;
    },
    createOscillator: () => {
      const oscillator = {
        ...node(),
        type: "sine",
        frequency: param(),
        start: vi.fn(),
        stop: vi.fn(),
      };
      oscillators.push(oscillator);
      return oscillator;
    },
    createBiquadFilter: () => {
      const filter = { ...node(), type: "lowpass", frequency: param(), Q: param() };
      filters.push(filter);
      return filter;
    },
    createBuffer: (_channels: number, length: number) => ({ getChannelData: () => new Float32Array(length) }),
    createBufferSource: () => {
      const source = { ...node(), buffer: null, start: vi.fn(), stop: vi.fn() };
      sources.push(source);
      return source;
    },
  };
  return { context: context as unknown as SoundContext, raw: context, oscillators, sources, gains, filters };
}

describe("the palettes", () => {
  it("cover every look with every sound", () => {
    expect(Object.keys(SOUND_PALETTES).sort()).toEqual([...EXPERIENCE_IDS].sort());
    for (const experience of EXPERIENCE_IDS) {
      for (const kind of SOUND_KINDS) {
        expect(SOUND_PALETTES[experience][kind].length, `${experience} ${kind}`).toBeGreaterThan(0);
      }
    }
  });

  it("keep every note audible, short and in range", () => {
    for (const experience of EXPERIENCE_IDS) {
      for (const kind of SOUND_KINDS) {
        const voices = SOUND_PALETTES[experience][kind];
        expect(scoreLength(voices), `${experience} ${kind}`).toBeLessThanOrEqual(2);
        for (const voice of voices) {
          expect(voice.at).toBeGreaterThanOrEqual(0);
          expect(voice.dur).toBeGreaterThanOrEqual(0.02);
          expect(voice.peak).toBeGreaterThan(0);
          expect(voice.peak).toBeLessThanOrEqual(0.6);
          if (voice.kind === "tone") {
            expect(voice.freq).toBeGreaterThan(50);
            expect(voice.freq).toBeLessThan(8_000);
            if (voice.glideTo !== undefined) expect(voice.glideTo).toBeGreaterThan(50);
          } else {
            expect(voice.band).toBeGreaterThan(100);
          }
        }
      }
    }
  });

  it("give distinct sound palettes their own score for every kind", () => {
    const palettes = [...new Set(Object.values(SOUND_PALETTES))];
    for (const kind of SOUND_KINDS) {
      const scores = palettes.map(palette => JSON.stringify(palette[kind]));
      expect(new Set(scores).size, kind).toBe(palettes.length);
    }
  });

  it("give every sound of a look its own score", () => {
    for (const experience of EXPERIENCE_IDS) {
      const scores = SOUND_KINDS.map((kind) => JSON.stringify(SOUND_PALETTES[experience][kind]));
      expect(new Set(scores).size, experience).toBe(SOUND_KINDS.length);
    }
  });

  it("make a call's ring a phrase that fills a second or more and its ringback a softer one", () => {
    const loudest = (voices: readonly SoundVoice[]) =>
      voices.reduce((peak, voice) => Math.max(peak, voice.peak), 0);
    for (const experience of EXPERIENCE_IDS) {
      const { ring, ringback } = SOUND_PALETTES[experience];
      expect(scoreLength(ring), `${experience} ring`).toBeGreaterThanOrEqual(1);
      expect(loudest(ringback), `${experience} ringback`).toBeLessThan(loudest(ring));
    }
  });
});

describe("volumeLevel", () => {
  it("scales on a squared curve, silent at zero", () => {
    expect(volumeLevel(0)).toBe(0);
    expect(volumeLevel(100)).toBe(1);
    expect(volumeLevel(50)).toBeCloseTo(0.25);
    expect(volumeLevel(50)).toBeLessThan(volumeLevel(100) / 2);
  });

  it("clamps, and takes a value that is not a number for silence", () => {
    expect(volumeLevel(250)).toBe(1);
    expect(volumeLevel(-10)).toBe(0);
    expect(volumeLevel(Number.NaN)).toBe(0);
  });
});

describe("the sound player", () => {
  it("renders the look's palette: sky is glass, night chimes, pixel chiptune, relay signals", () => {
    const wavesOf = (experience: (typeof EXPERIENCE_IDS)[number], kind: SoundKind = "message") => {
      const fake = fakeContext();
      expect(createSoundPlayer(() => fake.context).play(kind, experience, 80)).toBe(true);
      return new Set(fake.oscillators.map((oscillator) => oscillator.type));
    };
    expect(wavesOf("sky")).toEqual(new Set(["sine"]));
    expect(wavesOf("night")).toEqual(new Set(["triangle", "sine"]));
    expect(wavesOf("pixel")).toEqual(new Set(["square"]));
    expect(wavesOf("relay")).toEqual(new Set(["square"]));
    expect(wavesOf("relay", "mention")).toEqual(new Set(["sawtooth"]));
    expect(wavesOf("horizon")).toEqual(new Set(["sine"]));
    expect(wavesOf("lens")).toEqual(new Set(["sine"]));
  });

  it("renders Aperture's shutter with band-passed noise and the others without", () => {
    const lens = fakeContext();
    createSoundPlayer(() => lens.context).play("message", "lens", 80);
    expect(lens.sources.length).toBeGreaterThan(0);
    expect(lens.filters.some((filter) => filter.type === "bandpass")).toBe(true);
    const sky = fakeContext();
    createSoundPlayer(() => sky.context).play("message", "sky", 80);
    expect(sky.sources).toHaveLength(0);
  });

  it("schedules each note at its time after the current time and stops it", () => {
    const fake = fakeContext();
    createSoundPlayer(() => fake.context).play("message", "pixel", 80);
    const notes = SOUND_PALETTES.pixel.message;
    expect(fake.oscillators).toHaveLength(notes.length);
    fake.oscillators.forEach((oscillator, index) => {
      const at = oscillator.start.mock.calls[0][0] as number;
      expect(at).toBeCloseTo(2.01 + notes[index].at);
      expect(oscillator.stop.mock.calls[0][0] as number).toBeGreaterThan(at + notes[index].dur - 1e-9);
    });
  });

  it("adds the octave partial of a glass note as a second oscillator", () => {
    const fake = fakeContext();
    createSoundPlayer(() => fake.context).play("message", "sky", 80);
    expect(fake.oscillators).toHaveLength(SOUND_PALETTES.sky.message.length * 2);
  });

  it("glides a note to its target pitch", () => {
    const fake = fakeContext();
    createSoundPlayer(() => fake.context).play("voiceJoin", "pixel", 80);
    const glide = fake.oscillators[0].frequency.exponentialRampToValueAtTime;
    expect(glide).toHaveBeenCalledTimes(1);
    expect(glide.mock.calls[0][0]).toBe(600);
  });

  it("echoes a Horizon ping", () => {
    const fake = fakeContext();
    createSoundPlayer(() => fake.context).play("message", "horizon", 80);
    expect(fake.oscillators.length).toBe(4);
    const peaks = fake.gains
      .map((gain) => gain.gain.linearRampToValueAtTime.mock.calls[0]?.[0] as number | undefined)
      .filter((peak): peak is number => peak !== undefined && peak !== 1)
      .sort((left, right) => right - left);
    expect(peaks[0]).toBeGreaterThan(peaks[peaks.length - 1]);
  });

  it("sets the master level from the volume", () => {
    const fake = fakeContext();
    const player = createSoundPlayer(() => fake.context);
    player.play("message", "sky", 100);
    player.play("message", "sky", 50);
    // The master is the first gain node the player made.
    const calls = fake.gains[0].gain.setValueAtTime.mock.calls.map((call) => call[0] as number);
    expect(calls[0]).toBeCloseTo(1);
    expect(calls[1]).toBeCloseTo(0.25);
  });

  it("plays nothing at volume zero and does not even create the context", () => {
    const createContext = vi.fn(() => fakeContext().context);
    const player = createSoundPlayer(createContext);
    expect(player.play("message", "sky", 0)).toBe(false);
    expect(createContext).not.toHaveBeenCalled();
  });

  it("creates the context once, on the first sound", () => {
    const fake = fakeContext();
    const createContext = vi.fn(() => fake.context);
    const player = createSoundPlayer(createContext);
    expect(createContext).not.toHaveBeenCalled();
    player.play("message", "sky", 80);
    player.play("mention", "sky", 80);
    expect(createContext).toHaveBeenCalledTimes(1);
  });

  it("plays nothing where there is no audio", () => {
    expect(createSoundPlayer(() => null).play("message", "sky", 80)).toBe(false);
  });

  it.each(["suspended", "interrupted"] as const)("primes and wakes a %s context", (state) => {
    const fake = fakeContext(state);
    const createContext = vi.fn(() => fake.context);
    const player = createSoundPlayer(createContext);
    player.prime();
    expect(createContext).toHaveBeenCalledTimes(1);
    expect(fake.raw.resume).toHaveBeenCalledTimes(1);
    player.play("message", "sky", 80);
    expect(createContext).toHaveBeenCalledTimes(1);
    expect(fake.raw.resume).toHaveBeenCalledTimes(2);
  });

  it("does not wake a running context", () => {
    const fake = fakeContext("running");
    const player = createSoundPlayer(() => fake.context);
    player.prime();
    player.play("message", "sky", 80);
    expect(fake.raw.resume).not.toHaveBeenCalled();
  });

  it("survives a context that refuses to resume", () => {
    const fake = fakeContext("suspended");
    fake.raw.resume.mockReturnValue(Promise.reject(new Error("not allowed")));
    expect(() => createSoundPlayer(() => fake.context).play("message", "sky", 80)).not.toThrow();
  });
});

describe("the notification sounds", () => {
  function setup() {
    const played: { kind: SoundKind; experience: string; volume: number }[] = [];
    const player: SoundPlayer = {
      play: (kind, experience, volume) => {
        played.push({ kind, experience, volume });
        return true;
      },
      prime: () => undefined,
    };
    let now = 10_000;
    let volume = 60;
    let experience: (typeof EXPERIENCE_IDS)[number] = "sky";
    const sounds = createNotificationSounds({
      player,
      volume: () => volume,
      experience: () => experience,
      now: () => now,
    });
    return {
      sounds,
      played,
      tick: (ms: number) => void (now += ms),
      setVolume: (next: number) => void (volume = next),
      setExperience: (next: typeof experience) => void (experience = next),
    };
  }

  it("plays a sound in the look and at the volume of the moment", () => {
    const { sounds, played, tick, setVolume, setExperience } = setup();
    sounds.play("message");
    tick(SOUND_COOLDOWN_MS);
    setVolume(20);
    setExperience("relay");
    sounds.play("message");
    expect(played).toEqual([
      { kind: "message", experience: "sky", volume: 60 },
      { kind: "message", experience: "relay", volume: 20 },
    ]);
  });

  it("drops a sound that is not more important than the one just played", () => {
    const { sounds, played, tick } = setup();
    sounds.play("direct");
    tick(50);
    sounds.play("message");
    sounds.play("direct");
    sounds.play("voiceJoin");
    expect(played.map((entry) => entry.kind)).toEqual(["direct"]);
    tick(SOUND_COOLDOWN_MS);
    sounds.play("message");
    expect(played.map((entry) => entry.kind)).toEqual(["direct", "message"]);
  });

  it("lets a more important sound through at once", () => {
    const { sounds, played, tick } = setup();
    sounds.play("voiceLeave");
    tick(10);
    sounds.play("message");
    tick(10);
    sounds.play("friendRequest");
    tick(10);
    sounds.play("direct");
    tick(10);
    sounds.play("mention");
    expect(played.map((entry) => entry.kind)).toEqual(["voiceLeave", "message", "friendRequest", "direct", "mention"]);
  });

  it("lets a ring through over everything, and drops a ringback behind any news", () => {
    const { sounds, played, tick } = setup();
    sounds.play("mention");
    tick(10);
    sounds.play("ringback");
    tick(10);
    sounds.play("ring");
    expect(played.map((entry) => entry.kind)).toEqual(["mention", "ring"]);
  });

  it("does not start a cooldown for a sound that did not play", () => {
    const player: SoundPlayer = { play: vi.fn(() => false), prime: () => undefined };
    const sounds = createNotificationSounds({
      player,
      volume: () => 0,
      experience: () => "sky",
      now: () => 1,
    });
    sounds.play("message");
    sounds.play("message");
    expect(player.play).toHaveBeenCalledTimes(2);
  });
});

describe("installAudioPriming", () => {
  function fakeTarget() {
    const listeners = new Map<string, (event: Event) => void>();
    return {
      listeners,
      target: {
        addEventListener: vi.fn((type: string, listener: (event: Event) => void) => void listeners.set(type, listener)),
        removeEventListener: vi.fn((type: string) => void listeners.delete(type)),
      },
    };
  }

  it("primes once, on an activating gesture, and removes all gesture listeners", () => {
    const { listeners, target } = fakeTarget();
    const prime = vi.fn();
    installAudioPriming(target as unknown as Document, prime);
    expect([...listeners.keys()].sort()).toEqual(["keydown", "pointerdown", "pointerup", "touchend"]);
    listeners.get("keydown")?.(new Event("keydown"));
    expect(prime).toHaveBeenCalledTimes(1);
    expect(listeners.size).toBe(0);
  });

  it("waits for touchend instead of consuming a touch pointerdown before activation", () => {
    const { listeners, target } = fakeTarget();
    const prime = vi.fn();
    installAudioPriming(target as unknown as Document, prime);
    const down = Object.assign(new Event("pointerdown"), { pointerType: "touch" });
    listeners.get("pointerdown")?.(down);
    expect(prime).not.toHaveBeenCalled();
    expect(listeners.size).toBe(4);
    listeners.get("touchend")?.(new Event("touchend"));
    expect(prime).toHaveBeenCalledTimes(1);
    expect(listeners.size).toBe(0);
  });

  it("can be taken away before any gesture", () => {
    const { listeners, target } = fakeTarget();
    const prime = vi.fn();
    const remove = installAudioPriming(target as unknown as Document, prime);
    remove();
    expect(listeners.size).toBe(0);
    expect(prime).not.toHaveBeenCalled();
  });
});

describe("a context whose sound device died", () => {
  function manual() {
    const due = new Map<number, () => void>();
    let next = 0;
    const timers: SoundTimers = {
      set(callback, ms) {
        next += 1;
        if (ms === CLOCK_CHECK_MS) due.set(next, callback);
        return next;
      },
      clear: (handle) => void due.delete(handle as number),
    };
    const look = () => {
      const callbacks = [...due.values()];
      due.clear();
      callbacks.forEach((callback) => callback());
    };
    return { timers, due, look };
  }

  it("is replaced when its clock stands still, and the newest sound plays once on the new one", () => {
    const made = [fakeContext(), fakeContext()];
    const createContext = vi.fn(() => made[createContext.mock.calls.length - 1].context);
    const { timers, due, look } = manual();
    const stuck = vi.fn();
    const player = createSoundPlayer(createContext, timers, stuck);
    player.play("message", "pixel", 80);
    player.play("mention", "pixel", 80);
    expect(due.size).toBe(1);
    look();
    expect(stuck).toHaveBeenCalledTimes(1);
    expect(createContext).toHaveBeenCalledTimes(2);
    expect(made[1].oscillators).toHaveLength(SOUND_PALETTES.pixel.mention.length);
    made[1].raw.currentTime += 1;
    look();
    expect(createContext).toHaveBeenCalledTimes(2);
  });

  it("tries a sound no more than twice, and the next sound starts afresh", () => {
    const createContext = vi.fn(() => fakeContext().context);
    const { timers, due, look } = manual();
    const player = createSoundPlayer(createContext, timers);
    player.play("message", "sky", 80);
    look();
    look();
    expect(due.size).toBe(0);
    expect(createContext).toHaveBeenCalledTimes(2);
    player.play("message", "sky", 80);
    expect(createContext).toHaveBeenCalledTimes(3);
  });

  it("keeps a context whose clock moves", () => {
    const fake = fakeContext();
    const createContext = vi.fn(() => fake.context);
    const { timers, look } = manual();
    createSoundPlayer(createContext, timers).play("message", "sky", 80);
    fake.raw.currentTime += 0.5;
    look();
    expect(createContext).toHaveBeenCalledTimes(1);
  });
});

describe("the audio context rests", () => {
  /** Timers the test fires by hand, keyed by their delay. */
  function manualTimers() {
    const pending = new Map<number, { callback: () => void; ms: number }>();
    let next = 0;
    const timers: SoundTimers = {
      set(callback, ms) {
        // The look at the clock has its own tests.
        if (ms === CLOCK_CHECK_MS) return null;
        next += 1;
        pending.set(next, { callback, ms });
        return next;
      },
      clear(handle) {
        pending.delete(handle as number);
      },
    };
    const only = () => {
      expect(pending.size).toBe(1);
      return [...pending.values()][0];
    };
    // A timer that fires is gone, as a real one is.
    const fire = () => {
      const due = [...pending.values()];
      pending.clear();
      due.forEach((timer) => timer.callback());
    };
    return { timers, pending, only, fire };
  }

  /** The score's wall-clock rest: its end after a start 10 ms ahead, a stop margin, and the grace. */
  const restAfter = (voices: readonly SoundVoice[]) => (0.01 + scoreLength(voices) + 0.03) * 1_000 + SUSPEND_GRACE_MS;

  it("suspends the context once the last sound's tail and the grace have passed", () => {
    const fake = fakeContext();
    const { timers, only, fire, pending } = manualTimers();
    createSoundPlayer(() => fake.context, timers).play("message", "sky", 80);
    expect(only().ms).toBeCloseTo(restAfter(SOUND_PALETTES.sky.message), 6);
    expect(fake.raw.suspend).not.toHaveBeenCalled();
    fire();
    expect(fake.raw.suspend).toHaveBeenCalledTimes(1);
    expect(pending.size).toBe(0);
  });

  it("a later sound moves the suspension out: one timer, at the end of the longer score", () => {
    const fake = fakeContext();
    const { timers, only } = manualTimers();
    const player = createSoundPlayer(() => fake.context, timers);
    player.play("message", "sky", 80);
    player.play("ring", "sky", 80);
    expect(only().ms).toBeCloseTo(restAfter(SOUND_PALETTES.sky.ring), 6);
    // A shorter sound after it does not pull the suspension back.
    player.play("message", "sky", 80);
    expect(only().ms).toBeCloseTo(restAfter(SOUND_PALETTES.sky.ring), 6);
  });

  it("resumes a suspended context for the next sound, and rests again after it", async () => {
    const fake = fakeContext();
    fake.raw.suspend.mockImplementation(() => {
      fake.raw.state = "suspended";
      return Promise.resolve();
    });
    const { timers, fire, only } = manualTimers();
    const player = createSoundPlayer(() => fake.context, timers);
    player.play("message", "sky", 80);
    fire();
    expect(fake.raw.state).toBe("suspended");
    expect(fake.raw.resume).not.toHaveBeenCalled();
    expect(player.play("mention", "sky", 80)).toBe(true);
    expect(fake.raw.resume).toHaveBeenCalledTimes(1);
    expect(only().ms).toBeGreaterThan(SUSPEND_GRACE_MS);
  });

  it("rests after the priming press too, with only the grace to wait", () => {
    const fake = fakeContext();
    const { timers, only } = manualTimers();
    createSoundPlayer(() => fake.context, timers).prime();
    expect(only().ms).toBe(SUSPEND_GRACE_MS);
  });

  it("leaves a context that is not running alone, and survives one that refuses to suspend", async () => {
    const asleep = fakeContext("suspended");
    const first = manualTimers();
    createSoundPlayer(() => asleep.context, first.timers).play("message", "sky", 80);
    first.fire();
    expect(asleep.raw.suspend).not.toHaveBeenCalled();

    const stubborn = fakeContext();
    stubborn.raw.suspend.mockReturnValue(Promise.reject(new Error("not allowed")));
    const second = manualTimers();
    createSoundPlayer(() => stubborn.context, second.timers).play("message", "sky", 80);
    expect(() => second.fire()).not.toThrow();
    await Promise.resolve();
  });
});

describe("the audio context lent to the interface cues", () => {
  /** One timer at a time, as the player keeps: its delay, and the call that fires it. */
  function timerLog() {
    const log: { ms: number; fire(): void; live: boolean }[] = [];
    const timers: SoundTimers = {
      set(callback, ms) {
        // The look at the clock has its own tests.
        if (ms === CLOCK_CHECK_MS) return null;
        const entry = {
          ms,
          live: true,
          fire() {
            entry.live = false;
            callback();
          },
        };
        log.push(entry);
        return entry;
      },
      clear(handle) {
        (handle as { live: boolean }).live = false;
      },
    };
    const live = () => log.filter((entry) => entry.live);
    return { timers, live };
  }

  it("runs the cue's build on the awake context and keeps it awake until the sound ends, plus the grace", () => {
    const fake = fakeContext();
    const { timers, live } = timerLog();
    const player = createSoundPlayer(() => fake.context, timers);
    let lent: SoundContext | null = null;
    const played = player.withContext((context) => {
      lent = context;
      // Ends at context time 5, three seconds after the fake's clock.
      return 5;
    });
    expect(played).toBe(true);
    expect(lent).toBe(fake.context);
    expect(live()).toHaveLength(1);
    expect(live()[0]!.ms).toBeCloseTo((5 - 2) * 1_000 + SUSPEND_GRACE_MS, 6);
    live()[0]!.fire();
    expect(fake.raw.suspend).toHaveBeenCalledTimes(1);
  });

  it("does not pull the rest back for a shorter sound, and a longer one moves it out", () => {
    const fake = fakeContext();
    const { timers, live } = timerLog();
    const player = createSoundPlayer(() => fake.context, timers);
    player.withContext(() => 5);
    player.withContext(() => 3);
    expect(live()).toHaveLength(1);
    expect(live()[0]!.ms).toBeCloseTo(3_000 + SUSPEND_GRACE_MS, 6);
    player.withContext(() => 8);
    expect(live()).toHaveLength(1);
    expect(live()[0]!.ms).toBeCloseTo(6_000 + SUSPEND_GRACE_MS, 6);
  });

  it("shares one context and one rest with the notification sounds", () => {
    const fake = fakeContext();
    const { timers, live } = timerLog();
    const created = vi.fn(() => fake.context);
    const player = createSoundPlayer(created, timers);
    player.play("message", "sky", 80);
    player.withContext(() => 9);
    expect(created).toHaveBeenCalledTimes(1);
    expect(live()).toHaveLength(1);
    expect(live()[0]!.ms).toBeCloseTo((9 - 2) * 1_000 + SUSPEND_GRACE_MS, 6);
    // A notification sound that ends sooner leaves the lent one's rest alone.
    player.play("message", "sky", 80);
    expect(live()[0]!.ms).toBeCloseTo((9 - 2) * 1_000 + SUSPEND_GRACE_MS, 6);
  });

  it("wakes a suspended context for the lent sound", () => {
    const fake = fakeContext();
    fake.raw.suspend.mockImplementation(() => {
      fake.raw.state = "suspended";
      return Promise.resolve();
    });
    const { timers, live } = timerLog();
    const player = createSoundPlayer(() => fake.context, timers);
    player.withContext(() => 3);
    live()[0]!.fire();
    expect(fake.raw.state).toBe("suspended");
    expect(fake.raw.resume).not.toHaveBeenCalled();
    expect(player.withContext(() => 3)).toBe(true);
    expect(fake.raw.resume).toHaveBeenCalledTimes(1);
    expect(live()).toHaveLength(1);
  });

  it("builds nothing where there is no audio", () => {
    const build = vi.fn(() => 1);
    expect(createSoundPlayer(() => null).withContext(build)).toBe(false);
    expect(build).not.toHaveBeenCalled();
  });

  it("still lets the context rest when the sound could not be built", () => {
    const fake = fakeContext();
    const { timers, live } = timerLog();
    const player = createSoundPlayer(() => fake.context, timers);
    expect(() =>
      player.withContext(() => {
        throw new Error("no room for another node");
      }),
    ).toThrow("no room for another node");
    expect(live()).toHaveLength(1);
    live()[0]!.fire();
    expect(fake.raw.suspend).toHaveBeenCalledTimes(1);
  });
});
