// The worker draw registry (design-system 5.3.5): each pack's
// `portal/workerDraw.ts` registers its pure drawing programs here by
// experience id, and the one effects worker imports those modules
// statically. A program draws one frame of a portal canvas at time `t` of
// its nominal timeline: phase A runs from 0 to `revealAt` and holds there
// (the covered state) until the director's reveal message starts phase B,
// which ends at `duration`. This module runs inside the worker: no DOM, no
// React, no application data.

import type { ExperienceId } from "../../theme/experiences";

/** What a program draws from: its canvas size, the bitmaps it was given and plain parameters. */
export interface WorkerDrawInput {
  width: number;
  height: number;
  dpr: number;
  params: Readonly<Record<string, number | string | boolean>>;
  bitmaps: readonly ImageBitmap[];
}

/** Draws the frame at `t` ms of the nominal timeline (phase B starting at `revealAt`). */
export type WorkerFrame = (ctx: OffscreenCanvasRenderingContext2D, t: number) => void;

export interface WorkerProgram {
  readonly revealAt: number;
  readonly duration: number;
  /** Precomputes what the frames need (block lists, particle seeds) and returns the frame function. */
  create(input: WorkerDrawInput): WorkerFrame;
}

/** A pack's programs by name (for example `space`, `quick`, `glitch`). */
export type WorkerDraw = Readonly<Record<string, WorkerProgram>>;

const registry = new Map<ExperienceId, WorkerDraw>();

/** Called once by each pack's `workerDraw.ts` inside the effects worker; a later call replaces it. */
export function registerWorkerDraw(id: ExperienceId, draw: WorkerDraw): void {
  registry.set(id, draw);
}

export function workerProgram(id: ExperienceId, name: string): WorkerProgram | null {
  return registry.get(id)?.[name] ?? null;
}
