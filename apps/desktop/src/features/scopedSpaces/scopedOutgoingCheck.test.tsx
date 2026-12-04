import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { ScopedOutgoingTextCheck } from "../../bridge/scopedWordFilterBridge";
import {
  screenOutgoingText,
  useOutgoingScreen,
  type OutgoingVerdict,
} from "./scopedOutgoingCheck";

const SPACE_ID = "a".repeat(64);

/** A promise a test settles by hand. */
function deferred<T>() {
  let resolve: (value: T) => void = () => undefined;
  let reject: (reason: unknown) => void = () => undefined;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function answering(check: ScopedOutgoingTextCheck) {
  return vi.fn(async (_spaceId: string, _text: string) => check);
}

describe("what the filter makes of an outgoing text", () => {
  it("asks about that text in that Space", async () => {
    const check = answering({ blocked: [], held: [], blockedReasons: [], heldReasons: [] });
    await screenOutgoingText(SPACE_ID, "hello", check);
    expect(check).toHaveBeenCalledWith(SPACE_ID, "hello", []);
  });

  it("is clear when nothing matched", async () => {
    expect(await screenOutgoingText(SPACE_ID, "hello", answering({ blocked: [], held: [], blockedReasons: [], heldReasons: [] }))).toEqual({
      kind: "clear",
    });
  });

  it("names the entries that would hold it", async () => {
    const verdict = await screenOutgoingText(SPACE_ID, "buy casino", answering({ blocked: [], held: ["casino"], blockedReasons: [], heldReasons: [] }));
    expect(verdict).toEqual({ kind: "held", entries: ["casino"], reasons: [] });
  });

  it("names the entries that would refuse it, and refusing outranks holding", async () => {
    const verdict = await screenOutgoingText(
      SPACE_ID,
      "spam casino",
      answering({ blocked: ["spam"], held: ["casino"], blockedReasons: [], heldReasons: [] }),
    );
    expect(verdict).toEqual({ kind: "blocked", entries: ["spam"], reasons: [] });
  });

  it("goes unchecked, never stopping the send, when the check cannot be made", async () => {
    for (const failure of [{ code: "scoped_not_member" }, { code: "scoped_network_unavailable" }, new Error("x")]) {
      const check = vi.fn(async () => {
        throw failure;
      });
      expect(await screenOutgoingText(SPACE_ID, "hello", check)).toEqual({ kind: "unchecked" });
    }
  });
});

describe("a check that is slow", () => {
  it("counts as not made once its budget is spent, so the send goes on and the backend decides", async () => {
    vi.useFakeTimers();
    try {
      const never = () => new Promise<ScopedOutgoingTextCheck>(() => undefined);
      const verdict = screenOutgoingText("a".repeat(64), "hello", never, [], 400);
      await vi.advanceTimersByTimeAsync(400);
      expect(await verdict).toEqual({ kind: "unchecked" });
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("the composer's screen", () => {
  function mount(check: (spaceId: string, text: string) => Promise<ScopedOutgoingTextCheck>) {
    let screen: (text: string) => Promise<OutgoingVerdict | "busy"> = () => Promise.resolve("busy");
    function Probe() {
      screen = useOutgoingScreen(SPACE_ID, check);
      return null;
    }
    renderToStaticMarkup(<Probe />);
    return screen;
  }

  it("answers the verdict of the text it was given", async () => {
    const screen = mount(answering({ blocked: ["spam"], held: [], blockedReasons: [], heldReasons: [] }));
    expect(await screen("spam")).toEqual({ kind: "blocked", entries: ["spam"], reasons: [] });
  });

  it("answers busy while an earlier check is out, so a second Enter cannot send the text twice", async () => {
    const first = deferred<ScopedOutgoingTextCheck>();
    const check = vi.fn().mockReturnValueOnce(first.promise).mockResolvedValue({ blocked: [], held: [], blockedReasons: [], heldReasons: [] });
    const screen = mount(check);

    const pending = screen("hello");
    expect(await screen("hello")).toBe("busy");
    expect(check).toHaveBeenCalledTimes(1);

    first.resolve({ blocked: [], held: [], blockedReasons: [], heldReasons: [] });
    expect(await pending).toEqual({ kind: "clear" });
    // Once the check has ended the next Enter is checked like the first.
    expect(await screen("hello")).toEqual({ kind: "clear" });
    expect(check).toHaveBeenCalledTimes(2);
  });

  it("frees the screen again after a check that failed", async () => {
    const check = vi
      .fn()
      .mockRejectedValueOnce({ code: "scoped_network_unavailable" })
      .mockResolvedValue({ blocked: [], held: ["casino"], blockedReasons: [], heldReasons: [] });
    const screen = mount(check);
    expect(await screen("hello")).toEqual({ kind: "unchecked" });
    expect(await screen("hello")).toEqual({ kind: "held", entries: ["casino"], reasons: [] });
  });
});
