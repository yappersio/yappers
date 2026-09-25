import { describe, expect, it } from "vitest";

import {
  FEATURES,
  SAFETY_FRAMES,
  SAFETY_IDLE_TIMEOUT_MS,
  SAFETY_QUIET_MS,
  detectFeatures,
  startGraphicsCheck,
  type FeatureProbe,
  type SafetyCheckHost,
} from "./featureSupport";

function probe(supported: readonly string[], overrides: Partial<FeatureProbe> = {}): FeatureProbe {
  return {
    document: { startViewTransition: () => undefined },
    supports: (property, value) => supported.includes(value === undefined ? property : `${property}: ${value}`),
    entryTypes: ["long-animation-frame", "longtask"],
    ...overrides,
  };
}

const EVERYTHING = [
  "transition-timing-function: linear(0, 1)",
  "interpolate-size: allow-keywords",
  "field-sizing: content",
  "animation-timeline: scroll()",
  "width: round(nearest, 2.5px, 1px)",
];

describe("detectFeatures", () => {
  it("reports every feature a current WebView2 has", () => {
    expect(detectFeatures(probe(EVERYTHING))).toEqual({
      viewTransitions: true,
      linearEasing: true,
      interpolateSize: true,
      fieldSizing: true,
      scrollDrivenAnimations: true,
      cssRound: true,
      longAnimationFrame: true,
    });
  });

  it("falls back feature by feature", () => {
    const features = detectFeatures(
      probe(["field-sizing: content"], { document: {}, entryTypes: ["longtask"] }),
    );
    expect(features).toEqual({
      viewTransitions: false,
      linearEasing: false,
      interpolateSize: false,
      fieldSizing: true,
      scrollDrivenAnimations: false,
      cssRound: false,
      longAnimationFrame: false,
    });
  });

  it("treats a throwing CSS.supports as unsupported", () => {
    const features = detectFeatures(
      probe([], {
        supports: () => {
          throw new Error("unsupported syntax");
        },
      }),
    );
    expect(features.linearEasing).toBe(false);
    expect(features.cssRound).toBe(false);
  });

  it("detects nothing outside a browser", () => {
    expect(Object.values(FEATURES).every((value) => value === false)).toBe(true);
  });
});

describe("the graphics safety check", () => {
  function fakeHost(renderer: string | null = "ANGLE (Intel, Intel(R) UHD Graphics, Direct3D11)") {
    let idle: (() => void) | null = null;
    let timer: { callback: () => void; ms: number } | null = null;
    let frame: ((time: number) => void) | null = null;
    let hidden = false;
    const visibilityListeners = new Set<() => void>();
    const log: string[] = [];
    const host: SafetyCheckHost = {
      requestIdle(callback, timeoutMs) {
        log.push(`idle ${timeoutMs}`);
        idle = callback;
        return () => {
          idle = null;
        };
      },
      setTimer(callback, ms) {
        log.push(`timer ${ms}`);
        timer = { callback, ms };
        return () => {
          timer = null;
        };
      },
      requestFrame(callback) {
        frame = callback;
        return () => {
          frame = null;
        };
      },
      hidden: () => hidden,
      onVisibilityChange(listener) {
        visibilityListeners.add(listener);
        return () => visibilityListeners.delete(listener);
      },
      renderer: () => renderer,
    };
    return {
      host,
      log,
      fireIdle: () => idle?.(),
      fireTimer: () => timer?.callback(),
      /** Runs frames at the given intervals. */
      /** Delivers one frame at `start`, then one after each interval; returns the last time. */
      frames(intervals: number[], start = 1_000) {
        const deliver = (time: number) => {
          const next = frame;
          frame = null;
          next?.(time);
        };
        let time = start;
        deliver(time);
        for (const interval of intervals) {
          time += interval;
          deliver(time);
        }
        return time;
      },
      /** Like a browser: a visibility change fires its event; no frames run while hidden. */
      setHidden(value: boolean) {
        hidden = value;
        visibilityListeners.forEach((listener) => listener());
      },
      watchers: () => visibilityListeners.size,
      frameRequested: () => frame !== null,
    };
  }

  it("a software renderer tunes at once, with no sampling", () => {
    const fake = fakeHost("Google SwiftShader");
    const results: boolean[] = [];
    startGraphicsCheck(fake.host, (value) => results.push(value));
    expect(results).toEqual([true]);
    expect(fake.log).toEqual([]);
  });

  it("samples only after an idle callback (with a timeout) and a quiet delay", () => {
    const fake = fakeHost();
    const results: boolean[] = [];
    startGraphicsCheck(fake.host, (value) => results.push(value));
    expect(fake.log).toEqual([`idle ${SAFETY_IDLE_TIMEOUT_MS}`]);
    expect(fake.frameRequested()).toBe(false);
    fake.fireIdle();
    expect(fake.log).toEqual([`idle ${SAFETY_IDLE_TIMEOUT_MS}`, `timer ${SAFETY_QUIET_MS}`]);
    expect(fake.frameRequested()).toBe(false);
    fake.fireTimer();
    expect(fake.frameRequested()).toBe(true);
    fake.frames(Array.from({ length: SAFETY_FRAMES }, () => 16.7));
    expect(results).toEqual([false]);
  });

  it("tunes when the p95 interval exceeds 20 ms", () => {
    const fake = fakeHost();
    const results: boolean[] = [];
    startGraphicsCheck(fake.host, (value) => results.push(value));
    fake.fireIdle();
    fake.fireTimer();
    fake.frames(Array.from({ length: SAFETY_FRAMES }, (_, index) => (index % 10 === 0 ? 45 : 16.7)));
    expect(results).toEqual([true]);
  });

  it("discards the interval that spans a hidden window: the first visible frame adds none", () => {
    const fake = fakeHost();
    const results: boolean[] = [];
    startGraphicsCheck(fake.host, (value) => results.push(value));
    fake.fireIdle();
    fake.fireTimer();
    // 31 frames: 30 intervals.
    const time = fake.frames(Array.from({ length: 30 }, () => 16.7));
    // Hidden for a minute: a browser delivers no frames meanwhile.
    fake.setHidden(true);
    fake.setHidden(false);
    // 90 frames give 89 intervals if the first visible frame adds none: no result yet.
    const resumed = fake.frames(Array.from({ length: 89 }, () => 16.7), time + 60_000);
    expect(results).toEqual([]);
    // The 90th interval completes the 120.
    fake.frames([], resumed + 16.7);
    expect(results).toEqual([false]);
    expect(fake.watchers()).toBe(0);
  });

  it("cancelling stops a pending check", () => {
    const fake = fakeHost();
    const results: boolean[] = [];
    const cancel = startGraphicsCheck(fake.host, (value) => results.push(value));
    fake.fireIdle();
    cancel();
    fake.fireTimer();
    expect(fake.frameRequested()).toBe(false);
    expect(results).toEqual([]);
    expect(fake.watchers()).toBe(0);
  });
});
