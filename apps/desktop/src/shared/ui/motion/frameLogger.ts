// The development frame logger and review hooks (design-system 5.3.8, 5.5).
// During every portal it records requestAnimationFrame deltas and long
// animation frames, keyed by look and kind, with the phase marks the engine
// sets (phase A's start, navigate, arrival, phase B's actual and nominal
// start). `window.__HUB_PORTAL__` exposes the log, `freeze(kind, p)` (the
// next portal of that kind pauses at `p` of its nominal timeline) and the
// review lab's triggers. None of it exists in production builds: every
// entry point is behind `import.meta.env.DEV`, so it is tree-shaken. The
// frame recorder only reads times; it writes no style.

import type { LookId } from "../../theme/experiences";
import type { PortalKind } from "../../theme/themePack";
import { observeLongFrames, type LongFrame } from "./loafObserver";

export interface PortalLogEntry {
  /** Increases with every logged portal. */
  seq: number;
  look: LookId;
  kind: PortalKind;
  /** `full`, `quick`, `crossfade` or a lab director's name. */
  variant: string;
  /** Commit time (performance.now). */
  startedAt: number;
  endedAt: number | null;
  /**
   * Phase marks on the document timeline: `phaseAStart`, `navigate`,
   * `arrived` (null when the 700 ms limit revealed), `phaseBStart` (actual),
   * `phaseBNominal`, `phaseBEnd`, and `frozen` (the review fraction).
   */
  marks: Record<string, number | null>;
  /** requestAnimationFrame deltas in ms, in order. */
  rafDeltas: number[];
  /** The same deltas as frames, the shape `motion.mjs` grades. */
  frames: { at: number; durationMs: number }[];
  longFrames: LongFrame[];
}

/** Entries by `"<look>:<kind>"`, oldest first. */
export type PortalLog = Record<string, PortalLogEntry[]>;

export interface PortalLabHooks {
  /** Runs one lab portal (`crossfade`, `late-arrival`, `stress`); resolves at Settle. */
  travel(name: string): Promise<void>;
  readonly names: readonly string[];
}

export interface PortalDevHooks {
  readonly log: PortalLog;
  /** The next portal of `kind` pauses at `p` (0 to 1) of its nominal timeline. */
  freeze(kind: PortalKind, p: number): void;
  clear(): void;
  /** Set while the gallery's portal lab is mounted. */
  lab: PortalLabHooks | null;
}

declare global {
  interface Window {
    __HUB_PORTAL__?: PortalDevHooks;
  }
}

export interface PortalLogHandle {
  mark(name: string, value: number | null): void;
  end(at: number): void;
}

const NOOP_HANDLE: PortalLogHandle = { mark: () => undefined, end: () => undefined };

/** Entries kept per key. */
const LOG_LIMIT = 20;

const pendingFreeze = new Map<PortalKind, number>();
let seq = 0;

function devHooks(): PortalDevHooks | null {
  if (!import.meta.env.DEV || typeof window === "undefined") return null;
  window.__HUB_PORTAL__ ??= {
    log: {},
    freeze(kind, p) {
      pendingFreeze.set(kind, Math.max(0, Math.min(1, p)));
    },
    clear() {
      for (const key of Object.keys(this.log)) delete this.log[key];
    },
    lab: null,
  };
  return window.__HUB_PORTAL__;
}

/** Installs `window.__HUB_PORTAL__` in development builds; a no-op in production. */
export function installPortalDevHooks(): void {
  if (import.meta.env.DEV) devHooks();
}

/** Sets or clears the review lab's triggers (development builds only). */
export function setPortalLab(lab: PortalLabHooks | null): void {
  if (!import.meta.env.DEV) return;
  const hooks = devHooks();
  if (hooks !== null) hooks.lab = lab;
}

/** The freeze fraction requested for the next portal of `kind`, consumed by this call. */
export function takePortalFreeze(kind: PortalKind): number | null {
  if (!import.meta.env.DEV) return null;
  const p = pendingFreeze.get(kind);
  if (p === undefined) return null;
  pendingFreeze.delete(kind);
  return p;
}

/** Starts logging one portal at Commit; the handle's `end` stops the recorders. */
export function beginPortalLog(
  info: { look: LookId; kind: PortalKind; variant: string },
  at: number,
): PortalLogHandle {
  // Checked here, not only inside devHooks(), so the bundler drops the recorder in production.
  if (!import.meta.env.DEV) return NOOP_HANDLE;
  const hooks = devHooks();
  if (hooks === null) return NOOP_HANDLE;
  seq += 1;
  const entry: PortalLogEntry = {
    seq,
    look: info.look,
    kind: info.kind,
    variant: info.variant,
    startedAt: at,
    endedAt: null,
    marks: {},
    rafDeltas: [],
    frames: [],
    longFrames: [],
  };
  const key = `${info.look}:${info.kind}`;
  const list = (hooks.log[key] ??= []);
  list.push(entry);
  if (list.length > LOG_LIMIT) list.shift();

  let recording = true;
  let last: number | null = null;
  const step = (time: number) => {
    if (!recording) return;
    if (last !== null) {
      entry.rafDeltas.push(time - last);
      entry.frames.push({ at: time, durationMs: time - last });
    }
    last = time;
    requestAnimationFrame(step);
  };
  requestAnimationFrame(step);
  const stopLongFrames = observeLongFrames((frame) => entry.longFrames.push(frame));
  return {
    mark(name, value) {
      entry.marks[name] = value;
    },
    end(endAt) {
      recording = false;
      stopLongFrames();
      entry.endedAt = endAt;
    },
  };
}
