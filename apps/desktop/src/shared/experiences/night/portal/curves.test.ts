import { describe, expect, it } from "vitest";

import {
  RING_FLIGHT,
  RING_QUICK,
  SAMPLES,
  captionOpacity,
  flashOpacity,
  ghostEnvelope,
  lensFocus,
  lensZoom,
  phaseWindows,
  ringOpacity,
  ringRadius,
  ringTravel,
  sampleWindow,
  smooth,
  streakOpacity,
  tintOpacity,
  trainOpacity,
  worldZoom,
} from "./curves";
import { geometryOf, ringFlightTracks, ringLodOpacity } from "./spacePortal";

const pA = RING_FLIGHT.revealAt / RING_FLIGHT.duration;

describe("the ring flight's curves (design-system 4.2)", () => {
  it("keeps the mockup's phases: coverAt 560, revealAt 880, duration 1100; quick 120, 280, 440", () => {
    expect(RING_FLIGHT).toEqual({ duration: 1100, coverAt: 560, revealAt: 880 });
    expect(RING_QUICK).toEqual({ duration: 440, coverAt: 120, revealAt: 280 });
    expect(RING_FLIGHT.coverAt).toBeLessThanOrEqual(RING_FLIGHT.revealAt);
    expect(RING_QUICK.coverAt).toBeLessThanOrEqual(RING_QUICK.revealAt);
  });

  it("grows the ring from 14 px on a p^2.27 curve to R_end", () => {
    expect(ringRadius(0, 1286)).toBe(14);
    expect(ringRadius(1, 1286)).toBe(1286);
    expect(ringRadius(0.5, 1286)).toBeCloseTo(14 + 1272 * 0.5 ** 2.27, 6);
  });

  it("brings the ring's centre home by p 0.46 and the lens to 1x at p 1", () => {
    expect(ringTravel(0)).toBe(0);
    expect(ringTravel(0.46)).toBe(1);
    expect(lensZoom(0)).toBeCloseTo(1.4, 6);
    expect(lensZoom(1)).toBe(1);
    expect(lensFocus(0.5)).toBe(1);
    expect(lensFocus(1)).toBe(0);
    expect(worldZoom(1)).toBeCloseTo(1.9, 6);
  });

  it("clears every layer that must be gone before its phase ends", () => {
    expect(captionOpacity(pA)).toBe(0);
    expect(ringOpacity(1)).toBe(0);
    expect(streakOpacity(1)).toBe(0);
    expect(ghostEnvelope(1)).toBe(0);
    expect(trainOpacity(1)).toBe(0);
  });

  it("flashes once, peaking at 0.3 at p 0.86 (in phase B)", () => {
    expect(flashOpacity(0.86)).toBeCloseTo(0.3, 6);
    expect(flashOpacity(pA - 0.02)).toBe(0);
    expect(flashOpacity(1)).toBe(0);
  });

  it("samples 33 offsets per window, and phase A's hold pose is phase B's first frame", () => {
    for (const curve of [worldZoom, tintOpacity, streakOpacity, ghostEnvelope, ringOpacity, lensZoom, lensFocus, trainOpacity]) {
      const a = sampleWindow(curve, 0, pA);
      const b = sampleWindow(curve, pA, 1);
      expect(a).toHaveLength(SAMPLES);
      expect(b).toHaveLength(SAMPLES);
      expect(a[0]).toBe(curve(0));
      expect(a[SAMPLES - 1]).toBeCloseTo(b[0], 12);
      expect(b[SAMPLES - 1]).toBe(curve(1));
    }
  });

  it("keeps the smoothstep of the mockup", () => {
    expect(smooth(0, 1, 0.5)).toBe(0.5);
    expect(smooth(0.2, 0.4, 0.1)).toBe(0);
    expect(smooth(0.2, 0.4, 0.5)).toBe(1);
  });
});

describe("the ring flight's phase windows (plan 7.8: A ends by revealAt, B ends at duration)", () => {
  for (const [name, timing] of [
    ["full", RING_FLIGHT],
    ["quick", RING_QUICK],
  ] as const) {
    it(`fits every layer of the ${name} flight in its phase`, () => {
      const windows = phaseWindows(timing);
      expect(windows.a).toBe(timing.revealAt);
      expect(windows.regionsOut).toBe(timing.coverAt);
      expect(windows.regionsOut).toBeLessThanOrEqual(windows.a);
      expect(windows.a + windows.b).toBe(timing.duration);
      expect(windows.progressA).toBeCloseTo(timing.revealAt / timing.duration, 12);
    });
  }
});

describe("the ring flight's plan (plan 7.8: every layer's keyframes, bound at Prepare)", () => {
  const tokyo = { kind: "catalog", id: "night-copenhagen" } as const;
  const g = geometryOf(1440, 900, { left: 400, top: 12, width: 120, height: 36 }, tokyo);
  const full = ringFlightTracks({ g, quick: false, spin: true, train: { from: 300, to: 418 } });
  const quick = ringFlightTracks({ g, quick: true, spin: true, train: null });
  const opacityOf = (frame: Keyframe) => (typeof frame.opacity === "number" ? frame.opacity : 1);

  it("starts at the station's porthole and ends centred at 1.1 half diagonals", () => {
    expect(g.origin).toEqual([418, 30]);
    expect(g.target[0]).toBe(720);
    expect(g.rEnd).toBeCloseTo(Math.max(1286, (1.1 * Math.hypot(1440, 900)) / 2), 6);
  });

  it("ends every phase-A layer by revealAt and every phase-B layer at the duration", () => {
    for (const [tracks, timing] of [
      [full, RING_FLIGHT],
      [quick, RING_QUICK],
    ] as const) {
      for (const track of tracks) {
        if (track.phase === "A") expect(track.duration).toBeLessThanOrEqual(timing.revealAt);
        else expect(track.duration).toBe(timing.duration - timing.revealAt);
      }
    }
  });

  it("holds phase A's last pose as phase B's first, so nothing jumps at revealAt", () => {
    for (const name of ["lens", "view", "world", "ghost", "streaks", "overlay", "train"]) {
      const a = full.find((track) => track.name === name && track.phase === "A");
      const b = full.find((track) => track.name === name && track.phase === "B");
      if (a === undefined || b === undefined) continue;
      expect(b.keyframes[0].transform).toBe(a.keyframes[a.keyframes.length - 1].transform);
      expect(opacityOf(b.keyframes[0])).toBeCloseTo(opacityOf(a.keyframes[a.keyframes.length - 1]), 6);
    }
  });

  it("animates nothing that stays transparent through a phase", () => {
    for (const track of [...full, ...quick]) {
      expect(Math.max(...track.keyframes.map(opacityOf))).toBeGreaterThan(0);
    }
    expect(full.some((track) => track.name === "caption" && track.phase === "B")).toBe(false);
    expect(full.some((track) => track.name === "flash" && track.phase === "A")).toBe(false);
  });

  it("keeps the lens empty until the ring is 60 px wide", () => {
    const lens = full.find((track) => track.name === "lens" && track.phase === "A");
    expect(lens).toBeDefined();
    expect(opacityOf(lens!.keyframes[0])).toBeLessThanOrEqual(0.004);
    expect(opacityOf(lens!.keyframes[lens!.keyframes.length - 1])).toBe(1);
  });

  it("hands the ring across three levels of detail around p .62 and .78, never over full strength", () => {
    for (let p = 0; p <= 1; p += 0.01) {
      const sum = [0, 1, 2].reduce((total, index) => total + ringLodOpacity(index, p), 0);
      expect(sum).toBeCloseTo(1, 6);
    }
    expect(ringLodOpacity(0, 0.5)).toBe(1);
    expect(ringLodOpacity(1, 0.7)).toBe(1);
    expect(ringLodOpacity(2, 0.9)).toBe(1);
    expect(full.filter((track) => track.name.startsWith("ring-")).map((track) => track.name)).toEqual(
      expect.arrayContaining(["ring-0", "ring-1", "ring-2"]),
    );
    expect(quick.filter((track) => track.name.startsWith("ring-")).every((track) => track.name === "ring-0")).toBe(
      true,
    );
  });

  it("gives the quick flight no zoom, ghosts, streaks, flash, caption or train", () => {
    const names = new Set(quick.map((track) => track.name));
    for (const name of ["world", "blur", "ghost", "streaks", "flash", "caption", "train", "halo"]) {
      expect(names.has(name)).toBe(false);
    }
  });

  it("runs the train from the current station to the destination by p .85 and lights its halo", () => {
    const train = full.find((track) => track.name === "train" && track.phase === "B");
    expect(train?.keyframes[train.keyframes.length - 1].transform).toBe("translateX(418.0px)");
    expect(full.some((track) => track.name === "halo")).toBe(true);
  });
});
