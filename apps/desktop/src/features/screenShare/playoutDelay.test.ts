import { expect, it } from "vitest";

import {
  createPlayoutDelay,
  FLOOR_WINDOW_MS,
  PLAYOUT_MAX_MS,
  PLAYOUT_MIN_MS,
} from "./playoutDelay";

const FRAME_MS = 33;

it("shows a steady stream the least moment after its quickest arrival", () => {
  const playout = createPlayoutDelay();
  expect(playout.wait(0, 0)).toBe(0);
  for (let frame = 0; frame < 30; frame += 1) {
    playout.arrived(frame * FRAME_MS * 1_000, 500 + frame * FRAME_MS);
  }
  expect(playout.target()).toBe(PLAYOUT_MIN_MS);
  // A frame decoded the moment it arrived waits the least delay.
  expect(playout.wait(30 * FRAME_MS * 1_000, 500 + 30 * FRAME_MS)).toBe(PLAYOUT_MIN_MS);
  // One decoded late shows at once.
  expect(playout.wait(30 * FRAME_MS * 1_000, 600 + 30 * FRAME_MS)).toBe(0);
});

it("holds longer while arrivals jitter, never past the most", () => {
  const playout = createPlayoutDelay();
  for (let frame = 0; frame < 120; frame += 1) {
    const late = frame % 2 === 0 ? 0 : 30;
    playout.arrived(frame * FRAME_MS * 1_000, frame * FRAME_MS + late);
  }
  expect(playout.target()).toBeGreaterThan(PLAYOUT_MIN_MS);
  expect(playout.target()).toBeLessThanOrEqual(PLAYOUT_MAX_MS);
  for (let frame = 120; frame < 400; frame += 1) {
    const late = frame % 2 === 0 ? 0 : 200;
    playout.arrived(frame * FRAME_MS * 1_000, frame * FRAME_MS + late);
  }
  expect(playout.target()).toBe(PLAYOUT_MAX_MS);
  expect(playout.wait(0, -1_000)).toBe(PLAYOUT_MAX_MS);
});

it("follows a slower path once a window has passed, and forgets everything on a reset", () => {
  const playout = createPlayoutDelay();
  playout.arrived(0, 100);
  // The path slows by 200 ms: within the window the old floor stands.
  for (let at = 1; at <= 2 * FLOOR_WINDOW_MS / FRAME_MS; at += 1) {
    playout.arrived(at * FRAME_MS * 1_000, 300 + at * FRAME_MS);
  }
  const last = Math.floor(2 * FLOOR_WINDOW_MS / FRAME_MS);
  expect(playout.wait(last * FRAME_MS * 1_000, 300 + last * FRAME_MS))
    .toBeLessThanOrEqual(PLAYOUT_MAX_MS);
  expect(playout.wait(last * FRAME_MS * 1_000, 300 + last * FRAME_MS)).toBeGreaterThan(0);
  playout.reset();
  expect(playout.target()).toBe(PLAYOUT_MIN_MS);
  expect(playout.wait(0, 0)).toBe(0);
});
