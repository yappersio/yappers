// Aperture's timings and curves (design-system 4.3; the mockup's motion
// tokens and its portal, `portalApply(t, P)`, docs/design/mockups/lens/
// index.html "the portal"). Every portal quantity is a pure function of the
// progress `t` (0 to 1 of 1100 ms), ported literally; the directors sample
// them into keyframes. Lengths are given at the reference window (1440 x
// 900) and scaled by the directors. Raw durations are allowed in this
// module (plan 6.6).

// ---------------------------------------------------------------------------
// Small motion tokens.

/** `--ease-spring` (stiffness 380, damping 30), 500 ms. */
export const LENS_SPRING =
  "linear(0, 0.0668, 0.2154, 0.3899, 0.5571, 0.7002, 0.813, 0.896, 0.9531, 0.9893, 1.0099, 1.0198, 1.0227, 1.0215, 1.0182, 1.0143, 1.0105, 1.0071, 1.0045, 1.0025, 1.0012, 1.0003, 1)";
export const LENS_SPRING_MS = 500;
/** `--ease-out`. */
export const EASE_OUT = "cubic-bezier(0.22, 0.8, 0.24, 1)";
/** `--ease-in-out`. */
export const EASE_IN_OUT = "cubic-bezier(0.65, 0, 0.35, 1)";
/** A refreshing lens's dashed ring turns once in this long. */
export const SYNC_TURN_MS = 1_600;
/** `--breath`: the speaking ring's period. */
export const BREATH_MS = 1_700;
/** `.window__img` `drift`: the header window's and Home hero's slow pan. */
export const DRIFT_MS = 44_000;
/** `msgIn` (the group) and `lensIn` (its avatar lens). */
export const ARRIVAL_MS = 460;
export const ARRIVAL_LENS_MS = 620;
/** The delivery tick's second stroke draws in 300 ms after 90 ms; the first slides over `--d-base`. */
export const TICK_SLIDE_MS = 240;
export const TICK_DRAW_MS = 300;
export const TICK_DRAW_DELAY = 90;

// ---------------------------------------------------------------------------
// The portal's timeline.

/** The full portal (the mockup's `PORTAL_MS`, phases A to D). */
export const LENS_TIMING = { duration: 1_100, coverAt: 460, revealAt: 814 } as const;
/** The quick portal (design-system 4.3). */
export const LENS_QUICK_TIMING = { duration: 460, coverAt: 200, revealAt: 300 } as const;
/** The handoff from onboarding: the full portal's timeline from the Continue button. */
export const LENS_HANDOFF_TIMING = LENS_TIMING;

/** The mockup's phases, as fractions of the full portal. */
export const PH = { a: [0, 0.12], b: [0.12, 0.52], c: [0.52, 0.74], d: [0.74, 1] } as const;

/** The mockup's constants at 1440 x 900. */
export const REF = { w: 1_440, h: 900 } as const;
/** The lens's centre at the pass (`CENTER`, 720 x 446). */
export const CENTER_Y = 446 / 900;
/** The iris's radius in the barrel's 1000-unit space (`RIN`). */
export const RIN = 396;
export const BLADES = 9;
/** Apertures: wide open at rest, nearly closed, open at the pass (`A_OPEN`, `A_MIN`, `A_B`). */
export const A_OPEN = 1.16;
export const A_MIN = 0.3;
export const A_B = 0.8;
/** Glass diameters at the pass and through it (`G_B`, `G_C`), at the reference window. */
export const G_B = 590;
export const G_C = 3_200;
/** The focus disc's radius at the end of the pass. */
export const DISC_END = 2_400;
/** The reference `R_end` the diameters scale with (1.1 x the half diagonal of 1440 x 900). */
export const R_END_REF = (1.1 * Math.hypot(REF.w, REF.h)) / 2;

export const clamp01 = (value: number) => Math.min(1, Math.max(0, value));
export const lerp = (a: number, b: number, t: number) => a + (b - a) * t;
export const loglerp = (a: number, b: number, t: number) => Math.exp(lerp(Math.log(a), Math.log(b), t));
export const seg = (t: number, a: number, b: number) => clamp01((t - a) / (b - a));
export const smooth = (a: number, b: number, t: number) => {
  const x = seg(t, a, b);
  return x * x * (3 - 2 * x);
};

/** The mockup's easings (`E`). */
export const E = {
  inOutCubic: (x: number) => (x < 0.5 ? 4 * x * x * x : 1 - Math.pow(-2 * x + 2, 3) / 2),
  outCubic: (x: number) => 1 - Math.pow(1 - x, 3),
  inCubic: (x: number) => x * x * x,
  inQuad: (x: number) => x * x,
  inOutQuad: (x: number) => (x < 0.5 ? 2 * x * x : 1 - Math.pow(-2 * x + 2, 2) / 2),
  inOutSine: (x: number) => -(Math.cos(Math.PI * x) - 1) / 2,
} as const;

/** Where the portal happens: the window, its scale against the reference and the lens's origin. */
export interface PortalFrame {
  w: number;
  h: number;
  /** Glass diameters scale with `R_end`. */
  kr: number;
  /** The camera's widths scale with the window's width. */
  kx: number;
  /** The clicked lens: its glass's centre and diameter. */
  origin: { x: number; y: number; g: number };
  center: { x: number; y: number };
}

export function portalFrame(w: number, h: number, origin: { x: number; y: number; g: number } | null): PortalFrame {
  const rEnd = (1.1 * Math.hypot(w, h)) / 2;
  const center = { x: w / 2, y: CENTER_Y * h };
  return { w, h, kr: rEnd / R_END_REF, kx: w / REF.w, origin: origin ?? { ...center, g: 30 }, center };
}

/** The lens assembly at `t`: centre, glass diameter, aperture, barrel opacity and focus-ring turn. */
export interface LensPose {
  cx: number;
  cy: number;
  g: number;
  a: number;
  barrel: number;
  turn: number;
}

export function lensPose(t: number, frame: PortalFrame): LensPose {
  const sa = seg(t, ...PH.a);
  const sb = seg(t, ...PH.b);
  const sc = seg(t, ...PH.c);
  const eb = E.inOutCubic(sb);
  const { origin, center } = frame;
  const gB = G_B * frame.kr;
  const gC = G_C * frame.kr;
  const g =
    t < PH.b[0] ? origin.g * (1 - 0.07 * Math.sin(Math.PI * sa)) : sc > 0 ? loglerp(gB, gC, E.inCubic(sc)) : loglerp(origin.g, gB, eb);
  const a = t < PH.b[0] ? lerp(A_OPEN, A_MIN, E.inOutQuad(sa)) : sc > 0 ? lerp(A_B, A_OPEN, E.inQuad(sc)) : lerp(A_MIN, A_B, E.outCubic(sb));
  return {
    cx: lerp(origin.x, center.x, eb),
    cy: lerp(origin.y, center.y, E.inOutSine(sb)),
    g,
    a,
    barrel: t < PH.b[0] ? 0 : smooth(0, 0.3, sb),
    turn: 38 * eb + 24 * sc,
  };
}

/** The iris's rotation at aperture `a` (the mockup's `-.35 + (A_OPEN - a) * .9`, radians). */
export function irisRotation(a: number): number {
  return -0.35 + (A_OPEN - a) * 0.9;
}

/**
 * Blade `i` at aperture `a`, in the barrel's units about its centre: the
 * blade is the 40 degree wedge beyond one side of the opening (a regular
 * nine-gon of circumradius `a * RIN`), its apex at vertex `i + 1`, its
 * middle pointing at `angle + 90` degrees. Each blade is rigid: it only
 * turns and moves with the aperture, so a blade is one bitmap with a
 * transform.
 */
export function bladePose(i: number, a: number): { x: number; y: number; angle: number } {
  const angle = irisRotation(a) + ((i + 1) * 2 * Math.PI) / BLADES;
  const r = a * RIN;
  return { x: r * Math.cos(angle), y: r * Math.sin(angle), angle };
}

/** A place's camera: the picture `W` px wide with its normalised point `f` at the screen point `(sx, sy)`. */
export interface Camera {
  W: number;
  f: readonly [number, number];
  sx: number;
  sy: number;
}

/** The destination's framings the camera moves between, scaled to the window. */
export interface CameraFramings {
  lens: { k: number; f: readonly [number, number] };
  portal: { W: number; f: readonly [number, number] };
}

/** The destination's camera through phases A to C (phase D is `settleCamera`). */
export function passCamera(t: number, frame: PortalFrame, framings: CameraFramings, pose: LensPose): Camera {
  const sb = seg(t, ...PH.b);
  const sc = seg(t, ...PH.c);
  const eb = E.inOutCubic(sb);
  const portalW = framings.portal.W * frame.kx;
  const lensW = framings.lens.k * frame.origin.g;
  if (t < PH.b[0]) return { W: lensW, f: framings.lens.f, sx: pose.cx, sy: pose.cy };
  if (sc === 0) {
    const f: [number, number] = [lerp(framings.lens.f[0], framings.portal.f[0], eb), lerp(framings.lens.f[1], framings.portal.f[1], eb)];
    return { W: loglerp(lensW, portalW, eb), f, sx: pose.cx, sy: pose.cy };
  }
  return { W: lerp(portalW, portalW * 1.06, E.inOutQuad(sc)), f: framings.portal.f, sx: pose.cx, sy: pose.cy };
}

/** The focus disc (the sharp copy's mask) at `t`: its solid radius and feather; null while unmasked. */
export function focusDisc(t: number, pose: LensPose, frame: PortalFrame): { r: number; feather: number } | null {
  if (t < PH.b[0] || t >= PH.d[0]) return null;
  const sb = seg(t, ...PH.b);
  const sc = seg(t, ...PH.c);
  const open = pose.a * (pose.g / 2);
  const r = sc > 0 ? lerp(open * 0.82, DISC_END * frame.kr, E.inQuad(sc)) : open * 0.82 * E.inQuad(sb);
  return { r, feather: Math.max(30, open * 0.5) };
}

/** The header window's rectangle and its camera (the mockup's `P.win` and `P.winCam`). */
export interface SettleTarget {
  win: { x: number; y: number; w: number; h: number };
  /** The window's framing: the picture's width for its 200 px image box and its focal point. */
  camera: { W: number; f: readonly [number, number] };
}

/** Phase D's camera: from the full-window cover to the header window's framing. */
export function settleCamera(t: number, frame: PortalFrame, framings: CameraFramings, target: SettleTarget, aspect: number): Camera {
  const ed = E.inOutCubic(seg(t, ...PH.d));
  const W0 = framings.portal.W * frame.kx * 1.06;
  const W1 = Math.max(target.camera.W, 200, 48 * aspect);
  const H1 = W1 / aspect;
  // The window's image box is 200 px wide, starting 12 px before the 176 px window.
  const boxX = target.win.x - (200 - target.win.w) / 2;
  const clampX = Math.min(0, Math.max(200 - W1, 100 - target.camera.f[0] * W1));
  const clampY = Math.min(0, Math.max(target.win.h - H1, target.win.h / 2 - target.camera.f[1] * H1));
  const s1x = boxX + clampX + target.camera.f[0] * W1;
  const s1y = target.win.y + clampY + target.camera.f[1] * H1;
  const f: [number, number] = [lerp(framings.portal.f[0], target.camera.f[0], ed), lerp(framings.portal.f[1], target.camera.f[1], ed)];
  return { W: loglerp(W0, W1, ed), f, sx: lerp(frame.center.x, s1x, ed), sy: lerp(frame.center.y, s1y, ed) };
}

/** Phase D's clip: the window rectangle the full-window place contracts into (`inset(...)`). */
export function settleClip(t: number, frame: PortalFrame, target: SettleTarget): { l: number; t: number; r: number; b: number } {
  const ed = E.inOutCubic(seg(t, ...PH.d));
  const { win } = target;
  return { l: win.x * ed, t: win.y * ed, r: frame.w - (frame.w - win.x - win.w) * ed, b: frame.h - (frame.h - win.y - win.h) * ed };
}

/** The Space being left (`ui` in the mockup): its focus-out and its step back. */
export function oldOut(t: number): number {
  return E.outCubic(seg(t, 0, 0.42));
}

export function oldScale(t: number): number {
  return 1 - 0.045 * E.inOutCubic(seg(t, 0, 0.5));
}

export function captionPose(t: number): { opacity: number; y: number } {
  return { opacity: smooth(0.24, 0.38, t) * (1 - smooth(0.55, 0.64, t)), y: (1 - smooth(0.24, 0.38, t)) * 10 };
}

/** Evenly spaced progress values over `[from, to]`, `count` of them including both ends. */
export function samples(from: number, to: number, count: number): number[] {
  return Array.from({ length: count }, (_, index) => from + ((to - from) * index) / (count - 1));
}
