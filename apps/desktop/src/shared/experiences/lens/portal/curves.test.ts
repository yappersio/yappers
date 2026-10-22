import { describe, expect, it } from "vitest";

import { CATALOG_FRAMINGS } from "../art/scenes";
import {
  A_B,
  A_MIN,
  A_OPEN,
  BLADES,
  G_B,
  G_C,
  LENS_QUICK_TIMING,
  LENS_TIMING,
  PH,
  RIN,
  bladePose,
  captionPose,
  focusDisc,
  lensPose,
  oldOut,
  oldScale,
  passCamera,
  portalFrame,
  settleCamera,
  settleClip,
} from "./curves";
import { compose, invert, local, translateScale } from "./layers";

const ORIGIN = { x: 83, y: 77, g: 30 };
const FRAME = portalFrame(1440, 900, ORIGIN);
const FRAMINGS = CATALOG_FRAMINGS;
const TARGET = { win: { x: 300, y: 54, w: 176, h: 48 }, camera: FRAMINGS.win };

describe("Aperture portal timeline", () => {
  it("keeps the mockup's 1100 ms with the pass held from 814 (phase d) and the cover at 460", () => {
    expect(LENS_TIMING).toEqual({ duration: 1_100, coverAt: 460, revealAt: 814 });
    expect(PH.d[0] * LENS_TIMING.duration).toBeCloseTo(LENS_TIMING.revealAt, 6);
    expect(LENS_QUICK_TIMING.revealAt).toBeLessThan(LENS_QUICK_TIMING.duration);
    expect(LENS_QUICK_TIMING.coverAt).toBeLessThanOrEqual(LENS_QUICK_TIMING.revealAt);
  });

  it("scales the glass with R_end: the reference window takes the mockup's diameters", () => {
    expect(FRAME.kr).toBeCloseTo(1, 10);
    expect(FRAME.kx).toBe(1);
    expect(FRAME.center).toEqual({ x: 720, y: 446 });
    expect(portalFrame(2560, 1440, ORIGIN).kr).toBeGreaterThan(1.7);
  });
});

describe("Aperture lens poses (the mockup's portalApply)", () => {
  it("starts on the clicked lens, wide open, with no barrel", () => {
    const pose = lensPose(0, FRAME);
    expect(pose).toMatchObject({ cx: ORIGIN.x, cy: ORIGIN.y, g: ORIGIN.g, a: A_OPEN, barrel: 0, turn: 0 });
  });

  it("snaps the iris shut by 12 %, the glass breathing 7 % on the way", () => {
    expect(lensPose(PH.a[1] - 1e-9, FRAME).a).toBeCloseTo(A_MIN, 4);
    expect(lensPose(0.06, FRAME).g).toBeCloseTo(ORIGIN.g * 0.93, 4);
  });

  it("reaches the pass at 52 %: 590 px of glass at the centre, the iris at 0.80, the barrel on", () => {
    const pose = lensPose(PH.b[1], FRAME);
    expect(pose.cx).toBeCloseTo(720, 6);
    expect(pose.cy).toBeCloseTo(446, 6);
    expect(pose.g).toBeCloseTo(G_B, 4);
    expect(pose.a).toBeCloseTo(A_B, 6);
    expect(pose.barrel).toBe(1);
    expect(pose.turn).toBeCloseTo(38, 6);
  });

  it("passes through by 74 %: 3200 px of glass, the iris wide open again", () => {
    const pose = lensPose(PH.c[1], FRAME);
    expect(pose.g).toBeCloseTo(G_C, 3);
    expect(pose.a).toBeCloseTo(A_OPEN, 6);
    expect(pose.turn).toBeCloseTo(62, 6);
  });

  it("puts each blade's apex on a vertex of the nine-sided opening, 40 degrees apart", () => {
    for (const a of [A_MIN, A_B, A_OPEN]) {
      const poses = Array.from({ length: BLADES }, (_, index) => bladePose(index, a));
      for (const pose of poses) expect(Math.hypot(pose.x, pose.y)).toBeCloseTo(a * RIN, 6);
      expect(poses[1].angle - poses[0].angle).toBeCloseTo((2 * Math.PI) / BLADES, 10);
    }
  });

  it("racks the destination into focus: no disc while the iris snaps, then one growing from the centre", () => {
    expect(focusDisc(0.05, lensPose(0.05, FRAME), FRAME)).toBeNull();
    const early = focusDisc(0.2, lensPose(0.2, FRAME), FRAME);
    const late = focusDisc(0.5, lensPose(0.5, FRAME), FRAME);
    expect(early).not.toBeNull();
    expect(late!.r).toBeGreaterThan(early!.r);
    expect(focusDisc(0.8, lensPose(0.8, FRAME), FRAME)).toBeNull();
  });

  it("moves the camera from the lens framing to the portal framing, centred on the lens", () => {
    const start = passCamera(0, FRAME, FRAMINGS, lensPose(0, FRAME));
    expect(start).toMatchObject({ W: FRAMINGS.lens.k * ORIGIN.g, f: FRAMINGS.lens.f, sx: ORIGIN.x, sy: ORIGIN.y });
    const pass = passCamera(PH.b[1], FRAME, FRAMINGS, lensPose(PH.b[1], FRAME));
    expect(pass.W).toBeCloseTo(FRAMINGS.portal.W, 6);
    expect(pass.f).toEqual(FRAMINGS.portal.f);
    expect(passCamera(PH.c[1], FRAME, FRAMINGS, lensPose(PH.c[1], FRAME)).W).toBeCloseTo(FRAMINGS.portal.W * 1.06, 6);
  });
});

describe("Aperture settle (phase d)", () => {
  it("contracts the full window into the header window", () => {
    expect(settleClip(PH.d[0], FRAME, TARGET)).toEqual({ l: 0, t: 0, r: 1440, b: 900 });
    expect(settleClip(1, FRAME, TARGET)).toEqual({ l: 300, t: 54, r: 476, b: 102 });
  });

  it("ends with the window's framing: the focal point where the window's image box puts it", () => {
    const aspect = 16 / 9;
    const end = settleCamera(1, FRAME, FRAMINGS, TARGET, aspect);
    expect(end.f).toEqual(FRAMINGS.win.f);
    expect(end.W).toBeCloseTo(FRAMINGS.win.W, 6);
    const H = end.W / aspect;
    // The image box is 200 wide from 12 px before the window; the focal point sits at its centre unless clamped.
    const left = end.sx - end.f[0] * end.W;
    const top = end.sy - end.f[1] * H;
    expect(left).toBeLessThanOrEqual(288);
    expect(left + end.W).toBeGreaterThanOrEqual(488 - 1e-6);
    expect(top).toBeLessThanOrEqual(54);
    expect(top + H).toBeGreaterThanOrEqual(102 - 1e-6);
    const start = settleCamera(PH.d[0], FRAME, FRAMINGS, TARGET, aspect);
    expect(start).toMatchObject({ sx: 720, sy: 446, f: FRAMINGS.portal.f });
  });

  it("steps the old Space back to 0.955 as it focuses out, and names the way while the lens flies", () => {
    expect(oldOut(0)).toBe(0);
    expect(oldOut(0.42)).toBe(1);
    expect(oldScale(0.5)).toBeCloseTo(0.955, 6);
    expect(captionPose(0.3).opacity).toBeGreaterThan(0);
    expect(captionPose(0.7).opacity).toBe(0);
  });
});

describe("Aperture layer algebra", () => {
  it("composes a child's own transform under its parent back to what it must show on screen", () => {
    const parent = translateScale(12, -40, 3.5, 0.25);
    const wanted = translateScale(-100, 250, 0.8);
    const child = local(parent, wanted);
    const screen = compose(parent, child);
    expect(screen.a).toBeCloseTo(wanted.a, 10);
    expect(screen.d).toBeCloseTo(wanted.d, 10);
    expect(screen.e).toBeCloseTo(wanted.e, 10);
    expect(screen.f).toBeCloseTo(wanted.f, 10);
    const back = compose(invert(parent), parent);
    expect(back.a).toBeCloseTo(1, 10);
    expect(back.e).toBeCloseTo(0, 10);
  });
});
