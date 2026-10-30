import { fnv1a32, mulberry32 } from "../../../ui/art/seed";

export function hash(value: string): number {
  let n = fnv1a32(value);
  n ^= n >>> 16; n = Math.imul(n, 0x7feb352d); n ^= n >>> 15;
  return (Math.imul(n, 0x846ca68b) ^ n >>> 16) >>> 0;
}

export function planetParams(id: string, variant = 0) {
  const random = mulberry32(hash(`${id}:${variant}`));
  return {
    radius: 8 + random() * 4, squash: .65 + random() * .45,
    rings: random() < .48 ? 1 + Math.floor(random() * 3) : 0,
    tilt: random() * Math.PI, width: .7 + random() * 1.2, phase: .2 + random() * .9,
    sun: random() * Math.PI * 2, surface: Math.floor(random() * 6),
    dither: Math.floor(random() * 4), kind: random() < .14 ? 1 : random() < .15 ? 2 : 0,
    salt: random() * 1000,
    moons: Array.from({ length: Math.floor(random() * 4) }, () => ({
      angle: random() * Math.PI * 2, orbit: 12 + random() * 2, radius: .6 + random() * 1.2,
    })),
    craters: Array.from({ length: 5 }, () => ({
      x: random() * 1.5 - .75, y: random() * 1.5 - .75, radius: .12 + random() * .24,
    })),
  };
}
export type PlanetParams = ReturnType<typeof planetParams>;

function noise(x: number, y: number, salt: number) {
  const cell = (a: number, b: number) => {
    const n = Math.sin(a * 127.1 + b * 311.7 + salt) * 43758.5453;
    return n - Math.floor(n); };
  const ix = Math.floor(x), iy = Math.floor(y), fx = x - ix, fy = y - iy;
  const u = fx * fx * (3 - 2 * fx), v = fy * fy * (3 - 2 * fy);
  return (cell(ix, iy) * (1 - u) + cell(ix + 1, iy) * u) * (1 - v) +
    (cell(ix, iy + 1) * (1 - u) + cell(ix + 1, iy + 1) * u) * v;
}
export function planetPixels(p: PlanetParams, person = false) {
  const data = new Uint8Array(1024), ca = Math.cos(p.tilt), sa = Math.sin(p.tilt);
  for (let y = 0; y < 32; y++) for (let x = 0; x < 32; x++) {
    const dx = x - 15.5, dy = y - 15.5, r = p.kind === 1 ? p.radius * .68 : p.radius;
    const px = dx + (p.kind === 1 ? 4 : 0);
    const nx = (px * ca + dy * sa) / r, ny = (-px * sa + dy * ca) / (r * p.squash);
    const z = Math.sqrt(Math.max(0, 1 - nx * nx - ny * ny));
    let inside = nx * nx + ny * ny < 1;
    let light = .24 + Math.max(0, z * p.phase +
      (nx * Math.cos(p.sun) + ny * Math.sin(p.sun)) * .75) * .8;
    if (person) inside = nx * nx * 1.5 + (ny + .35) ** 2 * 1.8 < 1 ||
      nx * nx * .5 + (ny - 1.1) ** 2 * 1.2 < 1;
    else {
      const latitude = nx * sa + ny * ca;
      if (p.surface === 0) light *= .4 + .6 * Number(Math.sin(latitude * 20 + p.salt) > 0);
      if (p.surface === 1) light *= noise(nx * 3, ny * 3, p.salt) > .48 ? 1.25 : .25;
      if (p.surface === 2) for (const crater of p.craters) {
        const d = Math.hypot(nx - crater.x, ny - crater.y) / crater.radius;
        if (d < 1.2) light *= d < .8 ? .2 : 1.7;
      }
      if (p.surface === 3)
        light *= Math.sin(Math.hypot(nx + .2, (ny - .1) * 1.7) * 18) > 0 ? 1 : .35;
      if (p.surface === 4) light = Math.abs(latitude) > .65 ? .95 : light * .45;
      if (p.surface === 5) light *= .3 + noise(nx * 9, ny * 9, p.salt);
      const rx = dx * ca + dy * sa, ry = -dx * sa + dy * ca;
      const band = Math.hypot(rx / 15, ry / 4.5);
      if (p.rings && band > .65 && band < 1 && (!inside || ry > 0) &&
        ((band - .65) * (p.rings * 2 + 1) / .35) % 2 < p.width) { inside = true; light = .8; }
      if (p.kind === 1 && (dx - 7) ** 2 + (dy + 4) ** 2 < 18) { inside = true; light = .85; }
      if (p.kind === 2 && band > .9 && band < 1.1 && noise(x, y, p.salt) > .72) {
        inside = true; light = .8;
      }
      for (const moon of p.moons) if ((dx - Math.cos(moon.angle) * moon.orbit) ** 2 +
        (dy - Math.sin(moon.angle) * moon.orbit) ** 2 < moon.radius ** 2) {
        inside = true; light = 1;
      }
    }
    const bayer = (((x & 1) ^ (y & 1)) * 8 + (y & 1) * 4 +
      ((x >> 1 & 1) ^ (y >> 1 & 1)) * 2 + (y >> 1 & 1) + .5) / 16;
    if (!person && nx * nx + ny * ny < 1 &&
      (Math.hypot(Math.abs(nx) + 1 / r, ny) >= 1 ||
       Math.hypot(nx, Math.abs(ny) + 1 / (r * p.squash)) >= 1)) light = .95;
    const rank = p.dither === 0 ? bayer : p.dither === 1 ? ((x + y) % 4 + .5) / 4 :
      p.dither === 2 ? ((x % 3 === 0 ? 0 : 2) + (y % 3 === 0 ? 0 : 1) + .5) / 4 :
      noise(x * 17, y * 13, p.salt);
    data[y * 32 + x] = inside && light > rank ? 255 : 0;
  }
  return data;
}

export function pixelPath(data: Uint8Array): string {
  let path = "";
  data.forEach((value, i) => { if (value) path += `M${i % 32} ${i >> 5}h1v1h-1z`; });
  return path;
}

export interface PlanetMark {
  variant: number;
  params: PlanetParams;
  pixels: Uint8Array;
  path: string;
}

export function distinct(a: PlanetMark, b: PlanetMark): boolean {
  const p = a.params, q = b.params;
  const differences = [p.surface !== q.surface, p.dither !== q.dither,
    p.rings !== q.rings, p.kind !== q.kind, p.moons.length !== q.moons.length,
    Math.abs(p.radius - q.radius) > 2, Math.abs(p.squash - q.squash) > .18,
    Math.abs(p.phase - q.phase) > .3].filter(Boolean).length;
  return differences >= 3 &&
    a.pixels.reduce((n, value, i) => n + (value !== b.pixels[i] ? 1 : 0), 0) >= 80;
}

/** The caller owns one atlas per account/look lifetime; a bounded cache reuses recent marks. */
export class PlanetAtlas {
  private cache = new Map<string, PlanetMark>();
  constructor(private limit = 512) {}

  dock(ids: readonly string[]): ReadonlyMap<string, PlanetMark> {
    const marks = new Map<string, PlanetMark>();
    for (const id of new Set(ids)) {
      let mark = this.cache.get(id);
      let variant = mark?.variant ?? 0;
      const previous = [...marks.values()].slice(-8);
      if (mark && previous.some(other => !distinct(mark!, other))) { mark = undefined; variant++; }
      if (!mark) {
        for (let attempt = 0; attempt < 32; attempt++) {
          const params = planetParams(id, variant), pixels = planetPixels(params);
          mark = { variant, params, pixels, path: pixelPath(pixels) };
          if (previous.every(other => distinct(mark!, other))) break;
          variant++;
        }
      }
      this.cache.delete(id); this.cache.set(id, mark!);
      if (this.cache.size > this.limit) this.cache.delete(this.cache.keys().next().value!);
      marks.set(id, mark!);
    }
    return marks;
  }

  peek(id: string): PlanetMark | undefined { return this.cache.get(id); }
  clear(): void { this.cache.clear(); }
  get size(): number { return this.cache.size; }
}

/** Effects prepare pixels; render reads stable snapshots without touching the LRU. */
export class SpacePlanetCache {
  private atlas = new PlanetAtlas();
  private account: string | null = null;
  private order = "";
  private listeners = new Set<() => void>();
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };
  read(account: string | null, id: string): PlanetMark | undefined {
    return account === this.account ? this.atlas.peek(id) : undefined;
  }
  prepare(account: string | null, ids: readonly string[]): void {
    const order = ids.join(",");
    if (account === this.account && order === this.order) return;
    if (account !== this.account) { this.atlas.clear(); this.account = account; }
    this.atlas.dock(ids); this.order = order;
    this.listeners.forEach(listener => listener());
  }
  ensure(account: string | null, id: string): void {
    if (!this.read(account, id)) this.prepare(account, [id]);
  }
}
