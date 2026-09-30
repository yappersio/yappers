import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  DRAG_DROP_EVENT,
  DRAG_ENTER_EVENT,
  DRAG_LEAVE_EVENT,
  DRAG_OVER_EVENT,
  readDropEvent,
  subscribeFileDrops,
  type FileDropEvent,
} from "./fileDropBridge";

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

type Handler = (event: { payload: unknown }) => void;
const handlers = new Map<string, Handler>();
const stops: ReturnType<typeof vi.fn>[] = [];

beforeEach(() => {
  handlers.clear();
  stops.length = 0;
  vi.mocked(listen).mockReset();
  vi.mocked(listen).mockImplementation(async (name: string, handler: unknown) => {
    handlers.set(name, handler as Handler);
    const stop = vi.fn();
    stops.push(stop);
    return stop;
  });
});

/** Lets the listeners' registration settle. */
async function settle() {
  for (let round = 0; round < 6; round += 1) await Promise.resolve();
}

describe("reading a drag event", () => {
  it("reads the four events as Tauri shapes them", () => {
    const position = { x: 10, y: 20 };
    expect(readDropEvent("enter", { paths: ["C:\\a.txt"], position })).toEqual({
      type: "enter",
      paths: ["C:\\a.txt"],
      position,
    });
    expect(readDropEvent("over", { position })).toEqual({ type: "over", position });
    expect(readDropEvent("drop", { paths: ["C:\\a.txt", "C:\\b.txt"], position })).toEqual({
      type: "drop",
      paths: ["C:\\a.txt", "C:\\b.txt"],
      position,
    });
    expect(readDropEvent("leave", null)).toEqual({ type: "leave" });
  });

  it("refuses a payload that is not so shaped", () => {
    expect(readDropEvent("enter", { paths: "C:\\a.txt", position: { x: 1, y: 1 } })).toBeNull();
    expect(readDropEvent("drop", { paths: [""], position: { x: 1, y: 1 } })).toBeNull();
    expect(readDropEvent("drop", { paths: [1], position: { x: 1, y: 1 } })).toBeNull();
    expect(readDropEvent("over", { position: { x: "1", y: 1 } })).toBeNull();
    expect(readDropEvent("over", { position: { x: Number.NaN, y: 1 } })).toBeNull();
    expect(readDropEvent("over", null)).toBeNull();
    expect(readDropEvent("drop", undefined)).toBeNull();
  });
});

describe("listening for file drops", () => {
  it("registers the four native listeners once, however many listen, and hands each event on", async () => {
    const first: FileDropEvent[] = [];
    const second: FileDropEvent[] = [];
    const stopFirst = subscribeFileDrops((event) => first.push(event));
    const stopSecond = subscribeFileDrops((event) => second.push(event));
    await settle();
    expect(vi.mocked(listen)).toHaveBeenCalledTimes(4);
    expect([...handlers.keys()].sort()).toEqual(
      [DRAG_DROP_EVENT, DRAG_ENTER_EVENT, DRAG_LEAVE_EVENT, DRAG_OVER_EVENT].sort(),
    );

    handlers.get(DRAG_ENTER_EVENT)?.({ payload: { paths: ["C:\\a.txt"], position: { x: 1, y: 2 } } });
    handlers.get(DRAG_LEAVE_EVENT)?.({ payload: null });
    handlers.get(DRAG_OVER_EVENT)?.({ payload: { nonsense: true } });
    expect(first.map((event) => event.type)).toEqual(["enter", "leave"]);
    expect(second).toEqual(first);

    stopFirst();
    handlers.get(DRAG_OVER_EVENT)?.({ payload: { position: { x: 3, y: 4 } } });
    expect(first).toHaveLength(2);
    expect(second.map((event) => event.type)).toEqual(["enter", "leave", "over"]);
    stopSecond();
  });

  it("releases the native listeners with the last one, and registers again for the next", async () => {
    const stop = subscribeFileDrops(() => undefined);
    await settle();
    expect(stops).toHaveLength(4);
    stop();
    await settle();
    expect(stops.every((release) => release.mock.calls.length === 1)).toBe(true);
    stop();
    await settle();
    // A second call of the same stop changes nothing.
    expect(stops.every((release) => release.mock.calls.length === 1)).toBe(true);

    const again = subscribeFileDrops(() => undefined);
    await settle();
    expect(vi.mocked(listen)).toHaveBeenCalledTimes(8);
    again();
    await settle();
  });

  it("releases at once what registers after the last listener left", async () => {
    const stop = subscribeFileDrops(() => undefined);
    stop();
    await settle();
    expect(stops).toHaveLength(4);
    expect(stops.every((release) => release.mock.calls.length === 1)).toBe(true);
  });

  it("is no error where the event channel is missing", async () => {
    vi.mocked(listen).mockRejectedValue(new Error("no tauri"));
    const stop = subscribeFileDrops(() => undefined);
    await settle();
    expect(() => stop()).not.toThrow();
    await settle();
  });
});
