// Open Sky's cloud generator (design-system 11.6), ported literally from the
// concept mockup's "CLOUDS" section (docs/design/mockups/sky/index.html):
// cel-shaded cumulus masses of circular lobes, lit from the upper left, in a
// day or dusk palette. Pure: the same seed always gives the same SVG; no
// words (11.1). Exported for the portal's veil and rim and the empty states.

// ---------------------------------------------------------------------------
// Numbers and colours.

/** One decimal, as the mockup writes coordinates. */
export function f1(value: number): number {
  return Math.round(value * 10) / 10;
}

export function lerp(a: number, b: number, t: number): number {
  return a + (b - a) * t;
}

/** The mockup's xorshift generator (`makeRng`): the veil and rim keep the mockup's exact clouds. */
export function xorshiftRng(seed: number): () => number {
  let state = seed >>> 0 || 1;
  return () => {
    state ^= state << 13;
    state >>>= 0;
    state ^= state >>> 17;
    state ^= state << 5;
    state >>>= 0;
    return (state % 1_000_003) / 1_000_003;
  };
}

function hexRgb(hex: string): [number, number, number] {
  const value = Number.parseInt(hex.slice(1), 16);
  return [(value >> 16) & 255, (value >> 8) & 255, value & 255];
}

/** `a` moved towards `b` by `t` (the mockup's `mix`). */
function mixHex(a: string, b: string, t: number): string {
  const from = hexRgb(a);
  const to = hexRgb(b);
  return `#${from
    .map((value, index) => Math.round(value + (to[index] - value) * t).toString(16).padStart(2, "0"))
    .join("")}`;
}

// ---------------------------------------------------------------------------
// Clouds (the mockup's CLOUDS section).

export interface CloudPalette {
  hi: string;
  body: string;
  low: string;
  shade: string;
}

/** Cream tops, lavender-blue undersides, as in the artworks (`--cloud-*`). */
export const PAL_DAY: CloudPalette = { hi: "#fff8e2", body: "#f3e7cc", low: "#d9dbe6", shade: "#afbedb" };
/** The dusk clouds (design-system 4.1). */
export const PAL_DUSK: CloudPalette = { hi: "#ffd6c4", body: "#d79aa9", low: "#6f5f98", shade: "#4a467f" };

/** A palette hazed towards the far sky (`fadePal`). */
export function fadePal(palette: CloudPalette, t: number, toward = "#8fb0dc"): CloudPalette {
  return {
    hi: mixHex(palette.hi, toward, t),
    body: mixHex(palette.body, toward, t),
    low: mixHex(palette.low, toward, t),
    shade: mixHex(palette.shade, toward, t),
  };
}

/** Unique ids inside one SVG document (clip paths and gradients). */
export interface IdSource {
  next(): string;
}

export function idSource(prefix: string): IdSource {
  let count = 0;
  return {
    next() {
      count += 1;
      return `${prefix}${count}`;
    },
  };
}

interface Lobe {
  x: number;
  y: number;
  r: number;
  t: number;
}

/** Lobes of one mass in a local frame whose "up" points along `upAngle` (`massLobes`). */
export function massLobes(
  rnd: () => number,
  cx: number,
  cy: number,
  w: number,
  h: number,
  n: number,
  rMin: number,
  rMax: number,
  upAngle = -Math.PI / 2,
): Lobe[] {
  const ux = Math.cos(upAngle);
  const uy = Math.sin(upAngle);
  const vx = -uy;
  const vy = ux;
  const lobes: Lobe[] = [];
  for (let index = 0; index < n; index += 1) {
    const u = rnd() * 2 - 1;
    const dome = Math.sqrt(Math.max(0, 1 - u * u));
    const t = Math.pow(rnd(), 0.7) * dome;
    const r = (rMin + rnd() * (rMax - rMin)) * (0.42 + 0.58 * dome);
    const lx = (u * w) / 2;
    const ly = t * h;
    lobes.push({ x: cx + vx * lx + ux * ly, y: cy + vy * lx + uy * ly, r, t });
  }
  return lobes;
}

/**
 * One cloud mass (`massSVG`): the union of its lobes filled with a top-to-base
 * gradient, soft valleys and highlight caps on the billows lit by `light`.
 */
export function massSVG(
  ids: IdSource,
  rnd: () => number,
  lobes: readonly Lobe[],
  light: readonly [number, number],
  palette: CloudPalette,
  valleys = 0.35,
  upVector: readonly [number, number] | null = null,
  cap: { t: number; o: number } = { t: 0.3, o: 1 },
): string {
  const id = ids.next();
  const [lx, ly] = light;
  const up = upVector ?? light;
  let minU = Infinity;
  let maxU = -Infinity;
  let x0 = Infinity;
  let y0 = Infinity;
  let x1 = -Infinity;
  let y1 = -Infinity;
  for (const lobe of lobes) {
    const u = lobe.x * up[0] + lobe.y * up[1];
    minU = Math.min(minU, u - lobe.r);
    maxU = Math.max(maxU, u + lobe.r);
    x0 = Math.min(x0, lobe.x - lobe.r);
    y0 = Math.min(y0, lobe.y - lobe.r);
    x1 = Math.max(x1, lobe.x + lobe.r);
    y1 = Math.max(y1, lobe.y + lobe.r);
  }
  const cx = (x0 + x1) / 2;
  const cy = (y0 + y1) / 2;
  const cu = cx * up[0] + cy * up[1];
  const gx1 = cx + up[0] * (maxU - cu);
  const gy1 = cy + up[1] * (maxU - cu);
  const gx2 = cx + up[0] * (minU - cu);
  const gy2 = cy + up[1] * (minU - cu);
  let svg =
    `<defs><clipPath id="${id}">${lobes.map((p) => `<circle cx="${f1(p.x)}" cy="${f1(p.y)}" r="${f1(p.r)}"/>`).join("")}</clipPath>` +
    `<linearGradient id="${id}g" gradientUnits="userSpaceOnUse" x1="${f1(gx1)}" y1="${f1(gy1)}" x2="${f1(gx2)}" y2="${f1(gy2)}">` +
    `<stop offset="0" stop-color="${palette.hi}"/><stop offset=".3" stop-color="${palette.body}"/>` +
    `<stop offset=".68" stop-color="${palette.low}"/><stop offset="1" stop-color="${palette.shade}"/></linearGradient></defs>`;
  svg += `<g clip-path="url(#${id})"><rect x="${f1(x0)}" y="${f1(y0)}" width="${f1(x1 - x0)}" height="${f1(y1 - y0)}" fill="url(#${id}g)"/>`;
  const vals = lobes
    .filter((p) => p.t > 0.35 && rnd() < valleys)
    .sort((a, b) => b.x * up[0] + b.y * up[1] - (a.x * up[0] + a.y * up[1]));
  svg += `<g fill="${palette.shade}" fill-opacity=".32">${vals
    .map((p) => `<circle cx="${f1(p.x - lx * p.r * 0.22)}" cy="${f1(p.y - ly * p.r * 0.22)}" r="${f1(p.r * 0.9)}"/>`)
    .join("")}</g>`;
  svg += `<g fill="${palette.body}">${vals
    .map((p) => `<circle cx="${f1(p.x + lx * p.r * 0.06)}" cy="${f1(p.y + ly * p.r * 0.06)}" r="${f1(p.r * 0.84)}"/>`)
    .join("")}</g>`;
  svg += `<g fill="${palette.hi}" fill-opacity="${cap.o}">${lobes
    .filter((p) => p.t > cap.t)
    .map((p) => `<circle cx="${f1(p.x + lx * p.r * 0.3)}" cy="${f1(p.y + ly * p.r * 0.3)}" r="${f1(p.r * 0.62)}"/>`)
    .join("")}</g></g>`;
  return svg;
}

export interface CumulusSpec {
  x: number;
  y: number;
  w: number;
  h: number;
  n: number;
  rMin: number;
  rMax: number;
  palette: CloudPalette;
}

/** A sky cumulus (`cumulus`): lit from the upper left, soft caps. */
export function cumulus(ids: IdSource, rnd: () => number, spec: CumulusSpec): string {
  return massSVG(
    ids,
    rnd,
    massLobes(rnd, spec.x, spec.y, spec.w, spec.h, spec.n, spec.rMin, spec.rMax),
    [-0.5, -0.86],
    spec.palette,
    0.3,
    [-0.2, -0.98],
    { t: 0.5, o: 0.55 },
  );
}
