// Horizon's globe (design-system 4.4 "Shell", "Backdrop" and "Horizon arc";
// the mockup's geometry block, docs/design/mockups/horizon/index.html): one
// circle of radius 3200 px whose apex sits 50 px below the window's top,
// centred on the window. The limb is drawn on it, the Space beacons stand on
// it with fisheye spacing, the glint turns about its pivot and a portal rolls
// the world about the same pivot. Pure functions of the window width (CSS
// px); nothing here reads layout.

/** The arc's apex below the window's top (`--horizon-apex`). */
export const APEX_Y = 50;
/** The globe's radius (`--globe-radius`). */
export const GLOBE_R = 3_200;
/** The pivot's height: the world rolls and the glint turns about (W / 2, PIVOT_Y). */
export const PIVOT_Y = APEX_Y + GLOBE_R;
/** The mockup's window. */
const REFERENCE = { w: 1_440, h: 900 } as const;

/** The limb runs this far past both window edges (the mockup's `x0 = -60`). */
const LIMB_OVERHANG = 60;
/** The earth shade closes this far down (`L ... 420`). */
export const LIMB_SHADE_BOTTOM = 420;

export const clamp01 = (value: number): number => Math.max(0, Math.min(1, value));
export const lerp = (a: number, b: number, t: number): number => a + (b - a) * t;

/** The height of the arc at `x` in a window `width` wide. */
export function arcY(x: number, width: number): number {
  const dx = x - width / 2;
  return PIVOT_Y - Math.sqrt(GLOBE_R * GLOBE_R - dx * dx);
}

const fixed = (value: number) => value.toFixed(2);

/** The limb: the arc from 60 px before the window to 60 px after it (`limbD`). */
export function limbPath(width: number): string {
  const x0 = -LIMB_OVERHANG;
  const x1 = width + LIMB_OVERHANG;
  const arc = `A ${GLOBE_R} ${GLOBE_R} 0 0 1`;
  return `M ${x0} ${fixed(arcY(x0, width))} ${arc} ${x1} ${fixed(arcY(x1, width))}`;
}

/** The earth shade under the limb: the arc closed down to y 420. */
export function limbShadePath(width: number): string {
  const x0 = -LIMB_OVERHANG;
  const x1 = width + LIMB_OVERHANG;
  return `${limbPath(width)} L ${x1} ${LIMB_SHADE_BOTTOM} L ${x0} ${LIMB_SHADE_BOTTOM} Z`;
}

// ---------------------------------------------------------------------------
// The glint: a short light running along the limb (`.l-glint`, 11 s, starting
// at 1.2 s). The mockup moves a dash along the limb path; here one sprite (the
// dashes drawn from the apex along the arc) turns about the pivot, which
// moves it along the same circle on the compositor.

export const GLINT_PERIOD_MS = 11_000;
export const GLINT_DELAY_MS = 1_200;
/** The thin dash and the wide one (`stroke-dasharray: 110 3400` and `150 3360`). */
export const GLINT_DASHES = { thin: 110, wide: 150 } as const;
/** Both dash patterns repeat every 3510 px of the path. */
const GLINT_PATTERN = 3_510;
/** `stroke-dashoffset` runs from 3400 to -200 over the first 45 % of the period, then holds. */
const GLINT_OFFSET_FROM = 3_400;
const GLINT_OFFSET_TO = -200;
const GLINT_SWEEP = 0.45;

/** An arc of `length` px from the apex along the limb (clockwise), for the glint sprite. */
export function glintArc(width: number, length: number): string {
  const angle = length / GLOBE_R;
  const x1 = width / 2 + GLOBE_R * Math.sin(angle);
  const y1 = PIVOT_Y - GLOBE_R * Math.cos(angle);
  return `M ${fixed(width / 2)} ${APEX_Y} A ${GLOBE_R} ${GLOBE_R} 0 0 1 ${fixed(x1)} ${fixed(y1)}`;
}

/** The sprite's turn (degrees) that puts its start `s` px along the limb from the limb's start. */
function glintTurn(width: number, s: number): number {
  const start = Math.asin((-LIMB_OVERHANG - width / 2) / GLOBE_R);
  return ((start + s / GLOBE_R) * 180) / Math.PI;
}

/**
 * The glint's keyframes over one period: the dash starts `P - offset` along
 * the path while the offset is positive and `-offset` once it is not, so it
 * runs off the far end, comes back from the near end and rests 200 px in
 * until the period ends. The jump happens off the window.
 */
export function glintKeyframes(width: number): Keyframe[] {
  const wrap = (GLINT_OFFSET_FROM / (GLINT_OFFSET_FROM - GLINT_OFFSET_TO)) * GLINT_SWEEP;
  const turn = (s: number) => `rotate(${glintTurn(width, s).toFixed(4)}deg)`;
  return [
    { offset: 0, transform: turn(GLINT_PATTERN - GLINT_OFFSET_FROM) },
    { offset: wrap, transform: turn(GLINT_PATTERN) },
    { offset: wrap, transform: turn(0) },
    { offset: GLINT_SWEEP, transform: turn(-GLINT_OFFSET_TO) },
    { offset: 1, transform: turn(-GLINT_OFFSET_TO) },
  ];
}

// ---------------------------------------------------------------------------
// Beacons (`layoutRing`): the Space `k` places from the arc's focus stands at
// theta = 12.3deg * tanh(0.36 k) on the circle; sizes, halo, label, badge and
// opacity follow |k|.

const THETA_MAX_DEG = 12.3;
const THETA_SLOPE = 0.36;
/** Beacon diameters by |k| (`SIZE_TABLE`). */
export const BEACON_SIZES = [58, 40, 32, 24, 18, 14] as const;
/** Every beacon is one box this size, scaled (design-system 4.4). */
export const BEACON_BOX = BEACON_SIZES[0];
/** Beacons farther than this take no presses (`pointer-events: none` past 2.9). */
export const BEACON_REACH = 2.9;

/** The diameter at distance `a` from the focus (`sizeAt`). */
function beaconSize(a: number): number {
  const index = Math.min(4, Math.floor(a));
  const fraction = Math.min(1, a - index);
  return lerp(BEACON_SIZES[index], BEACON_SIZES[index + 1], fraction);
}

export interface BeaconPose {
  /** The lens centre on the arc. */
  x: number;
  y: number;
  size: number;
  /** `size / BEACON_BOX`. */
  scale: number;
  /** 1 at the focus, 0 from one place away (`--act`). */
  act: number;
  /** The label's opacity (`--lab`). */
  label: number;
  /** The beacon's opacity. */
  opacity: number;
  /** The badge's opacity (`--badge`). */
  badge: number;
  /** Stacking: nearer the focus is higher. */
  z: number;
  /** Whether it takes presses. */
  reachable: boolean;
}

/**
 * Where the beacon `k` places from the focus stands in a window `width` wide.
 * Wide windows scale the arc's fan by the width ratio to the power 1.5.
 * Below 1100 px, fixed spacing in a separate row keeps discs and toolbar clear.
 */
export function beaconPose(k: number, width: number): BeaconPose {
  const a = Math.abs(k);
  // Before the arc reaches the toolbar, reserve a separate row instead of compressing its discs.
  if (width < 1100) {
    const size = beaconSize(a);
    const x = width / 2 + k * 64;
    const visible = a <= BEACON_REACH && x - size / 2 >= 8 && x + size / 2 <= width - 8;
    return {
      x, y: arcY(x, width), size, scale: size / BEACON_BOX,
      act: Math.max(0, 1 - a), label: a === 0 ? 1 : 0,
      opacity: visible ? 1 : 0, badge: visible ? 1 : 0,
      z: 100 - Math.round(a * 10), reachable: visible,
    };
  }
  const spread = Math.min(1, width / REFERENCE.w) ** 1.5;
  // In the narrowest windows the second ring's labels would meet the first's: they fade sooner.
  const labelEdge = Math.min(2.15, Math.max(1.15, 1.15 + (spread - 0.4) * 5));
  const theta = (THETA_MAX_DEG * spread * Math.tanh(k * THETA_SLOPE) * Math.PI) / 180;
  const size = beaconSize(a);
  return {
    x: width / 2 + GLOBE_R * Math.sin(theta),
    y: PIVOT_Y - GLOBE_R * Math.cos(theta),
    size,
    scale: size / BEACON_BOX,
    act: Math.max(0, 1 - a),
    label: clamp01(1 - (a - labelEdge) / 0.55),
    opacity: clamp01(1 - (a - 2.35) / 0.75),
    badge: clamp01(1 - (a - 2) / 0.4),
    z: 100 - Math.round(a * 10),
    reachable: a <= BEACON_REACH,
  };
}

/** A beacon's pose as the custom properties its parts are placed by (shell-horizon.css). */
export function poseProperties(pose: BeaconPose): Record<string, string> {
  const px = (value: number) => `${Math.round(value * 100) / 100}px`;
  const num = (value: number) => String(Math.round(value * 1000) / 1000);
  return {
    "--hx": px(pose.x),
    "--hy": px(pose.y),
    "--hs": num(pose.scale),
    "--act": num(pose.act),
    "--lab": num(pose.label),
    "--beacon-opacity": num(pose.opacity),
    "--badge": num(pose.badge),
  };
}

// ---------------------------------------------------------------------------
// The world's frame: each place is framed so its horizon sits on the apex.
// Worlds are baked taller than the window (a bleed above and below) so a
// portal can roll them about the pivot without showing their edges.

export const WORLD_BLEED = { top: 96, bottom: 64 } as const;

/**
 * A scene box at the mockup's 1440 x 900 (left, top, width, height, its
 * horizon on the apex at y 50), placed for another window with its horizon at
 * `apexY`: scaled about the horizon so it always covers the window, from the
 * world's bleed above to its bleed below.
 */
export function placeScene(
  box: { left: number; top: number; w: number; h: number },
  width: number,
  height: number,
  apexY: number = APEX_Y,
): { left: number; top: number; w: number; h: number } {
  const above = (apexY + WORLD_BLEED.top) / (APEX_Y - box.top);
  const below = (height + WORLD_BLEED.bottom - apexY) / (box.top + box.h - APEX_Y);
  const k = Math.max(width / REFERENCE.w, height / REFERENCE.h, above, below);
  return {
    left: width / 2 + (box.left - REFERENCE.w / 2) * k,
    top: apexY + (box.top - APEX_Y) * k,
    w: box.w * k,
    h: box.h * k,
  };
}
