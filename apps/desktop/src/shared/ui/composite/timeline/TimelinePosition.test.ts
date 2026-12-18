import { describe, expect, it } from "vitest";

import { INITIAL_STICK, type ScrollMetrics, type StickState } from "../stickToBottom";
import { TimelinePosition, type ReaderIntent } from "./TimelinePosition";

// A real scroll box clamps when content shrinks, and dispatches a separate
// scroll event after writes. Keep the measured row in content coordinates.
function scroller(stick: StickState = INITIAL_STICK, archived = false) {
  const position = new TimelinePosition(stick, archived);
  let top = 0;
  const writes: number[] = [];
  const box: ScrollMetrics = {
    scrollHeight: 2600, clientHeight: 600,
    get scrollTop() { return Math.min(top, Math.max(0, this.scrollHeight - this.clientHeight)); },
    set scrollTop(value) { writes.push(value); top = value; },
  };
  let row: number | null = null;
  function layout(reader: boolean | ReaderIntent = false, jumping = false, count = 20, displacement?: number,
    windowingReset = false, settledNewer = false) {
    const intent = typeof reader === "boolean" ? reader ? "either" : null : reader;
    return position.reconcile(box, count, intent, jumping, () => row === null ? null : row - box.scrollTop,
      () => displacement ?? null, windowingReset, settledNewer);
  }
  function move(value: number, input = true) {
    top = value;
    layout(input);
    row = position.atNewest ? null : box.scrollTop;
  }
  layout();
  return { position, box, writes, layout, move, anchor: (y: number) => { row = y; } };
}

describe("one timeline position across layout and input", () => {
  it("follows estimates in either direction, then late images, embeds and composer resizes", () => {
    const { box, writes, layout } = scroller();
    for (const [height, viewport] of [[4100, 600], [1200, 600], [1890, 600], [2030, 480], [2030, 660]]) {
      box.scrollHeight = height;
      box.clientHeight = viewport;
      layout();
      expect(box.scrollTop).toBe(height - viewport);
      const count = writes.length;
      layout(true);
      expect(writes).toHaveLength(count);
    }
  });

  it("does not undo small trackpad steps or downward momentum after the input timer expires", () => {
    const { move, position, box, writes, layout } = scroller();
    for (const top of [1996, 1989, 1970, 600]) {
      move(top);
      layout();
      expect(box.scrollTop).toBe(top);
    }
    expect(position.atNewest).toBe(false);
    for (const top of [1000, 1400, 1700, 2000]) {
      move(top, false);
      expect(box.scrollTop).toBe(top);
    }
    expect(position.atNewest).toBe(true);
    expect(writes).toEqual([2000]);
  });

  it("finishes a downward scroll when the end estimate grows in the same commit", () => {
    const { position, box, move, layout } = scroller();
    move(1400);
    box.scrollHeight += 700;
    move(2000);
    expect(position.atNewest).toBe(true);
    expect(box.scrollTop).toBe(2700);
    box.scrollHeight -= 300;
    layout();
    expect(box.scrollTop).toBe(2400);
  });

  it.each([40, 204, 205, 240])("checks follow after a 180 px newer band becomes %i px of messages", (height) => {
    const { position, box, move, layout } = scroller(INITIAL_STICK, true);
    box.scrollHeight = 3600 + 180;
    move(3180);
    expect(position.atNewest).toBe(false);

    position.windowChanged(false);
    box.scrollHeight = 3600 + height;
    expect(layout("down", false, 21, undefined, false, true)).toBe("layout");
    const gap = box.scrollHeight - box.clientHeight - box.scrollTop;
    expect(gap).toBe(Math.max(0, height - 180));
    position.append({ own: false, fromOthers: 1 });
    box.scrollHeight += 240;
    layout();
    expect(box.scrollHeight - box.clientHeight - box.scrollTop).toBe(gap <= 24 ? 0 : gap + 240);
    expect(position.atNewest).toBe(gap <= 24);
  });

  it("does not forget a reader when a replacement window briefly fits the viewport", () => {
    const { box, move, layout, position } = scroller();
    move(530);
    box.scrollHeight = box.clientHeight;
    layout();
    expect(position.stick.lastTop).toBe(530);
    box.scrollHeight = 3100;
    layout();
    expect(box.scrollTop).toBe(530);
  });

  it("preserves the reader through prepends and late resizes above and below the anchor", () => {
    const { move, anchor, box, layout, position } = scroller();
    move(700);
    box.scrollHeight += 800;
    anchor(1500);
    layout();
    expect(box.scrollTop).toBe(1500);
    box.scrollHeight += 60;
    anchor(1560);
    layout();
    expect(box.scrollTop).toBe(1560);
    box.scrollHeight += 300;
    box.clientHeight -= 110;
    layout();
    expect(box.scrollTop).toBe(1560);
    expect(position.atNewest).toBe(false);
  });

  it("review regression preserves a 40 px wheel step across a 3000 px prepend", () => {
    const { box, move, anchor, layout } = scroller();
    move(570);
    box.scrollHeight += 3000;
    anchor(3570);
    box.scrollTop = 530;
    expect(layout("up", false, 40, 3000)).toBe("moved");
    expect(box.scrollTop).toBe(3530);
  });

  it("keeps the last reader offset through a zero clamp during the windowing commit", () => {
    const { box, move, anchor, layout } = scroller();
    move(530);
    box.scrollHeight += 3000;
    anchor(3530);
    box.scrollTop = 0;
    expect(layout("up", false, 120, 3000, true)).toBe("layout");
    expect(box.scrollTop).toBe(3530);
  });

  it.each(["commit first", "scroll first"] as const)(
    "preserves a real wheel step to zero during a windowed prepend with the %s",
    (order) => {
      const { box, move, anchor, layout } = scroller();
      move(40);
      if (order === "scroll first") move(0);
      box.scrollHeight += 3000;
      anchor(order === "scroll first" ? 3000 : 3040);
      box.scrollTop = 0;
      // This list was already windowed when its older page arrived.
      layout("up", false, 140, 3000);
      expect(box.scrollTop).toBe(3000);
    },
  );

  it.each(["commit first", "scroll first"] as const)(
    "keeps a real wheel step to zero when windowing starts with the %s",
    (order) => {
      const { box, move, anchor, layout, position } = scroller();
      move(40);
      position.noteWheel(-40, box.scrollTop);
      if (order === "scroll first") move(0);
      box.scrollHeight += 2000;
      anchor(order === "scroll first" ? 2000 : 2040);
      box.scrollTop = 0;
      layout("up", false, 150, 2000, true);
      expect(box.scrollTop).toBe(2000);
    },
  );

  it("counts incoming messages while away, clears at the real bottom and follows subsequent arrivals", () => {
    const { move, box, layout, position } = scroller();
    move(720);
    position.append({ own: false, fromOthers: 2 });
    box.scrollHeight += 100;
    layout();
    expect(box.scrollTop).toBe(720);
    expect(position.stick.unseen).toBe(2);
    move(2100);
    expect(position.stick.unseen).toBe(0);
    position.append({ own: false, fromOthers: 1 });
    box.scrollHeight += 90;
    layout();
    expect(box.scrollTop).toBe(2190);
  });

  it("an own send overrides an old anchor even at unchanged height and tracks later estimates", () => {
    const { position, box, layout, move } = scroller();
    move(500);
    position.append({ own: true, fromOthers: 0 });
    layout();
    expect(box.scrollTop).toBe(2000);
    box.scrollHeight += 310;
    layout();
    expect(box.scrollTop).toBe(2310);
    move(1200);
    layout();
    expect(box.scrollTop).toBe(1200);
  });

  it("never treats the bottom of an archive page as newest, even during a pending send or jump", () => {
    const { position, box, move, layout } = scroller(INITIAL_STICK, true);
    move(2000);
    expect(position.atNewest).toBe(false);
    move(600);
    const request = {};
    position.follow(request);
    box.scrollHeight += 330;
    layout();
    expect(position.awaitingNewest).toBe(true);
    expect(box.scrollTop).toBe(600);
    expect(position.finishNewest(request, true)).toBe(true);
    expect(position.awaitingNewest).toBe(true);
    position.windowChanged(false);
    box.scrollHeight = 1000;
    layout();
    expect(position.atNewest).toBe(true);
    expect(box.scrollTop).toBe(400);
  });

  it("keeps a pending newest request through residual scrolling and releases it on failure", () => {
    const { position, box, move, layout } = scroller(INITIAL_STICK, true);
    move(600);
    const request = {};
    position.follow(request);
    box.scrollTop = 700;
    expect(layout()).toBe("layout");
    expect(position.awaitingNewest).toBe(true);
    expect(position.finishNewest({}, false)).toBe(false);
    expect(position.finishNewest(request, false)).toBe(true);
    expect(position.awaitingNewest).toBe(false);
    move(800);
    expect(box.scrollTop).toBe(800);
  });

  it("lets the reader abandon send-follow after a failed newest read", () => {
    const { box, move, position, layout } = scroller(INITIAL_STICK, true);
    move(350);
    const request = {};
    position.follow(request, true);
    position.finishNewest(request, false);
    expect(position.followingWriter).toBe(true);
    expect(position.awaitingNewest).toBe(false);
    position.release();
    position.windowChanged(false);
    layout();
    expect(position.atNewest).toBe(false);
    expect(box.scrollTop).toBe(350);
  });

  it("lets a message jump land at zero and a newest jump supersede it", () => {
    const { position, box, layout } = scroller();
    position.release();
    box.scrollTop = 0;
    layout(false, true);
    expect(box.scrollTop).toBe(0);
    position.follow();
    layout();
    expect(box.scrollTop).toBe(2000);
  });

  it("holds an explicit newest jump through an offset change from the previous scroll", () => {
    const { position, box, layout, move } = scroller();
    move(500);
    position.follow();
    layout();
    box.scrollTop = 1200;
    layout();
    expect(box.scrollTop).toBe(2000);
    expect(position.atNewest).toBe(true);
    move(1750);
    expect(box.scrollTop).toBe(1750);
    expect(position.atNewest).toBe(false);
  });

  it("preserves the anchor when the browser moves opposite to the wheel gesture", () => {
    const { box, layout, move, anchor } = scroller();
    move(500);
    box.scrollTop = 1000;
    expect(layout("down")).toBe("moved");
    anchor(1000);
    box.scrollTop = 650;
    expect(layout("down")).toBe("layout");
    expect(box.scrollTop).toBe(1000);
    box.scrollTop = 850;
    expect(layout("up")).toBe("moved");
    expect(box.scrollTop).toBe(850);
  });

  it("retains the reading offset across hidden, empty and clamped commits", () => {
    const { move, layout, box, position } = scroller();
    move(650);
    box.clientHeight = 0;
    expect(layout()).toBe("hidden");
    box.scrollTop = 0;
    box.clientHeight = 600;
    layout(false, false, 0);
    layout();
    expect(box.scrollTop).toBe(650);
    box.scrollTop = 0;
    layout();
    expect(box.scrollTop).toBe(650);
    expect(position.atNewest).toBe(false);
    move(0);
    expect(box.scrollTop).toBe(0);
  });

  it("clamps a collapsed row to the real bottom with no blank space or synthetic floor", () => {
    const { anchor, move, box, layout } = scroller();
    move(1300);
    anchor(1300);
    box.scrollHeight = 1000;
    layout();
    expect(box.scrollHeight).toBe(1000);
    expect(box.scrollTop).toBe(400);
  });
});
