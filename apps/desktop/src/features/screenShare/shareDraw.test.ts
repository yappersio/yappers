import { beforeEach, describe, expect, it } from "vitest";

import type { DrawnStroke, OverlayStroke, OverlayTarget } from "../../bridge/screenShareBridge";

import { drawStore } from "./drawStore";
import { createShareDraw, type ShareDrawHost } from "./shareDraw";

const peer = (seed: string) => ({ accountId: `acc${seed}`, deviceId: `dev${seed}` });
const target: OverlayTarget = { surface: "monitor", width: 1_920, height: 1_080, native: false };

function stroke(id: number): DrawnStroke {
  return { drawer: peer("1"), color: 2, stroke: id, width: 4, end: false, points: [1, 2, 3, 4] };
}

/** Lets the overlay's answer settle. */
const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

function host(shown = true) {
  const timers = new Map<number, () => void>();
  let next = 1;
  const drawn: OverlayStroke[][] = [];
  const calls = { show: 0, hide: 0 };
  const fake: ShareDrawHost = {
    showOverlay: async () => {
      calls.show += 1;
      return shown;
    },
    hideOverlay: async () => {
      calls.hide += 1;
    },
    drawOverlay: async (strokes) => void drawn.push([...strokes]),
    setTimeout: (run) => {
      timers.set(next, run);
      next += 1;
      return next - 1;
    },
    clearTimeout: (timer) => void timers.delete(timer),
    overlay: true,
  };
  const runTimers = () => {
    const due = [...timers.values()];
    timers.clear();
    for (const run of due) run();
  };
  return { fake, drawn, calls, runTimers, timers };
}

describe("the sharer's draw overlay", () => {
  beforeEach(() => drawStore.setState({ viewers: {}, requests: [], drawing: [] }));

  it("opens with the first grant, takes strokes batched, and closes with the last", async () => {
    const { fake, drawn, calls, runTimers } = host();
    const draw = createShareDraw(fake);
    const handlers = draw.handlers(() => target);
    handlers.onDrawers?.([peer("1")], []);
    expect(drawStore.getState().requests).toEqual([peer("1")]);
    expect(calls.show).toBe(0);
    handlers.onDrawers?.([], [{ peer: peer("1"), color: 2 }]);
    expect(calls.show).toBe(1);
    await settle();
    handlers.onStroke?.(stroke(1));
    handlers.onStroke?.(stroke(1));
    runTimers();
    expect(drawn).toHaveLength(1);
    expect(drawn[0]).toHaveLength(2);
    expect(drawn[0]?.[0]).toMatchObject({ key: "acc1:dev1:1", color: 2, points: [1, 2, 3, 4] });
    handlers.onDrawers?.([], []);
    expect(calls.hide).toBe(1);
    // Closed: strokes go nowhere.
    handlers.onStroke?.(stroke(2));
    runTimers();
    expect(drawn).toHaveLength(1);
  });

  it("clears every request, grant, overlay and timer when the share ends", async () => {
    const { fake, drawn, calls, timers } = host();
    const draw = createShareDraw(fake);
    const handlers = draw.handlers(() => target);
    handlers.onDrawers?.([peer("2")], [{ peer: peer("1"), color: 0 }]);
    await settle();
    handlers.onStroke?.(stroke(1));
    expect(timers.size).toBe(1);
    draw.end();
    expect(timers.size).toBe(0);
    expect(drawn).toHaveLength(0);
    expect(calls.hide).toBe(1);
    expect(drawStore.getState()).toMatchObject({ requests: [], drawing: [] });
    // A late event of the ended share changes nothing.
    handlers.onDrawers?.([peer("3")], []);
    expect(drawStore.getState().requests).toEqual([]);
  });

  it("hides an overlay that finishes opening after the grant already ended", async () => {
    const base = host();
    let answer!: (shown: boolean) => void;
    const calls = { show: 0, hide: 0 };
    const draw = createShareDraw({
      ...base.fake,
      showOverlay: () => {
        calls.show += 1;
        return new Promise<boolean>((resolve) => { answer = resolve; });
      },
      hideOverlay: async () => {
        calls.hide += 1;
      },
    });
    const handlers = draw.handlers(() => target);
    handlers.onDrawers?.([], [{ peer: peer("1"), color: 0 }]);
    // The grant ends while the window is still being built: hide finds nothing.
    handlers.onDrawers?.([], []);
    expect(calls.show).toBe(1);
    expect(calls.hide).toBe(1);
    answer(true);
    await settle();
    // The late answer hides the window it opened.
    expect(calls.hide).toBe(2);
  });

  it("keeps strokes on the viewers only where no overlay shows", async () => {
    const { fake, drawn, runTimers } = host(false);
    const draw = createShareDraw(fake);
    const handlers = draw.handlers(() => ({ surface: "window", width: 0, height: 0, native: false }));
    handlers.onDrawers?.([], [{ peer: peer("1"), color: 0 }]);
    await settle();
    handlers.onStroke?.(stroke(1));
    runTimers();
    expect(drawn).toHaveLength(0);
  });
});

it("hides on a window and follows the last monitor with the same grant", async () => {
  const { fake, calls } = host();
  const widths: number[] = [];
  fake.showOverlay = async source => {
    widths.push(source.width);
    return true;
  };
  const draw = createShareDraw(fake);
  let current = target;
  draw.handlers(() => current).onDrawers?.([], [{ peer: peer("1"), color: 2 }]);
  current = { ...target, surface: "window" };
  draw.retarget();
  expect(calls.hide).toBe(1);
  current = { ...target, width: 1440 };
  draw.retarget();
  current = { ...target, width: 2560 };
  draw.retarget();
  await settle();
  expect(widths).toEqual([target.width, 2560]);
  draw.end();
});
