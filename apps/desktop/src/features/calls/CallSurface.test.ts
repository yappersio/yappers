import { expect, it } from "vitest";
import { stageUnmountDelay } from "./CallSurface";

it("unmounts a collapsed stage at once without motion and never waits on transitionend alone", () => {
  expect(stageUnmountDelay("reduced", false)).toBe(0);
  expect(stageUnmountDelay(undefined, true)).toBe(0);
  expect(stageUnmountDelay("full", true)).toBe(0);
  expect(stageUnmountDelay(undefined, false)).toBe(250);
  expect(stageUnmountDelay("full", false)).toBe(250);
});
