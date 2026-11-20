import { describe, expect, it } from "vitest";

import type { ViewBox } from "./runnerVisibility";
import { trackViewBox, type FrameScheduler } from "./viewTracker";

function manualFrames(): FrameScheduler & { run(): void } {
  let pending: (() => void) | null = null;
  return {
    request(callback) {
      pending = callback;
      return 1;
    },
    cancel() {
      pending = null;
    },
    run() {
      const callback = pending;
      pending = null;
      callback?.();
    },
  };
}

describe("mini app view box tracking", () => {
  it("follows the pane when a docked column to the right of the stage moves it without a resize", () => {
    const frames = manualFrames();
    let box: ViewBox = { left: 1460, top: 120, right: 1920, bottom: 1000 };
    const reported: ViewBox[] = [];
    const stop = trackViewBox(() => box, (next) => reported.push(next!), frames);
    expect(reported).toEqual([box]);

    // Same frame, nothing moved: nothing reported.
    frames.run();
    expect(reported).toHaveLength(1);

    // The member column opens at the window's end: the 460 px pane slides 300 px left.
    box = { left: 1160, top: 120, right: 1620, bottom: 1000 };
    frames.run();
    expect(reported).toEqual([
      { left: 1460, top: 120, right: 1920, bottom: 1000 },
      { left: 1160, top: 120, right: 1620, bottom: 1000 },
    ]);

    stop();
    box = { left: 0, top: 0, right: 10, bottom: 10 };
    frames.run();
    expect(reported).toHaveLength(2);
  });
});
