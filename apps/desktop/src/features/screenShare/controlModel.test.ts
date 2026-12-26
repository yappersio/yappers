import { describe, expect, it } from "vitest";

import { CONTROL_EVENT_KIND, CONTROL_KEY, CONTROL_MODIFIER } from "../../bridge/screenShareBridge";

import {
  ControlBatcher,
  EscapeTwice,
  NO_CONTROL,
  TouchGesture,
  committedText,
  controlAnswered,
  controlButton,
  controlKeyOf,
  controlKeyUpOf,
  controlModifiers,
  controlPoint,
  isTextKey,
  refusalNotice,
  type ViewerControl,
} from "./controlModel";

const peer = (id: string) => ({ accountId: id, deviceId: id });

describe("the control button", () => {
  it("asks, waits, controls and hides where the share cannot be controlled", () => {
    const available: ViewerControl = { ...NO_CONTROL, availability: "ready" };
    expect(controlButton(available, 0)).toEqual({ kind: "ask", disabled: false });
    expect(controlButton({ ...available, own: "asked" }, 0)).toEqual({ kind: "asked" });
    expect(controlButton({ ...available, own: "controlling" }, 0)).toEqual({ kind: "controlling" });
    expect(controlButton({ ...available, availability: "unsupported" }, 0)).toEqual({ kind: "hidden" });
    expect(controlButton({ ...available, restUntil: 5 }, 4)).toEqual({ kind: "ask", disabled: true });
    expect(controlButton({ ...available, restUntil: 5 }, 5)).toEqual({ kind: "ask", disabled: false });
  });

  it("keeps who controls and this device's own grant apart", () => {
    const other = controlAnswered(NO_CONTROL, { status: "activity", controller: peer("b") }, 0, 10);
    expect(other.controller).toEqual(peer("b"));
    expect(other.own).toBe("idle");
    const granted = controlAnswered(
      { ...NO_CONTROL, availability: "ready", own: "asked" },
      { status: "granted", allowShortcuts: true },
      0,
      10,
    );
    expect(granted.own).toBe("controlling");
    expect(granted.allowShortcuts).toBe(true);
    expect(controlButton(granted, 0)).toEqual({ kind: "controlling" });
    // A grant nobody asked for is never this device's: it must not capture.
    const unsolicited = controlAnswered(
      { ...NO_CONTROL, availability: "ready" },
      { status: "granted", allowShortcuts: true },
      0,
      10,
    );
    expect(unsolicited).toEqual({ ...NO_CONTROL, availability: "ready" });
  });

  it("rests after a no and says which no once", () => {
    const declined = controlAnswered(
      { ...NO_CONTROL, availability: "ready", own: "asked" },
      { status: "declined" },
      1_000,
      10_000,
    );
    expect(declined.own).toBe("idle");
    expect(declined.restUntil).toBe(11_000);
    expect(refusalNotice(declined)).toBe("declined");
    expect(refusalNotice({ ...declined, answer: "none" })).toBeNull();
  });

  it("hides the button when the sharer says the monitor cannot be controlled", () => {
    const unavailable = controlAnswered(
      { ...NO_CONTROL, availability: "ready" },
      { status: "unavailable" },
      0,
      10,
    );
    expect(unavailable.availability).toBe("unsupported");
    expect(controlButton(unavailable, 0)).toEqual({ kind: "hidden" });
  });
});

describe("input mapping", () => {
  it("normalises a point inside the picture and clamps the edges", () => {
    const box = { left: 100, top: 50, width: 800, height: 600 };
    expect(controlPoint(100, 50, box)).toEqual({ x: 0, y: 0 });
    expect(controlPoint(900, 650, box)).toEqual({ x: 65_535, y: 65_535 });
    expect(controlPoint(-50, 1_000, box)).toEqual({ x: 0, y: 65_535 });
    expect(controlPoint(500, 350, box)).toEqual({ x: 32_768, y: 32_768 });
  });

  it("maps modifiers and the special keys", () => {
    expect(controlModifiers({ ctrlKey: true, altKey: false, shiftKey: true, metaKey: false }))
      .toBe(CONTROL_MODIFIER.control | CONTROL_MODIFIER.shift);
    expect(controlKeyOf("Enter")).toBe(CONTROL_KEY.enter);
    expect(controlKeyOf("F12")).toBe(CONTROL_KEY.f12);
    expect(controlKeyOf("F13")).toBeNull();
    expect(controlKeyOf("a")).toBeNull();
    expect(controlKeyOf("a", CONTROL_MODIFIER.control)).toBe(CONTROL_KEY.a);
    expect(controlKeyOf("V", CONTROL_MODIFIER.control)).toBe(CONTROL_KEY.v);
    expect(controlKeyOf("ArrowLeft")).toBe(CONTROL_KEY.arrowLeft);
  });

  it("releases a chord's letter even after its modifier went up first", () => {
    const batch = new ControlBatcher();
    batch.key(true, CONTROL_KEY.control, CONTROL_MODIFIER.control);
    batch.key(true, CONTROL_KEY.c, CONTROL_MODIFIER.control);
    batch.key(false, CONTROL_KEY.control, 0);
    // Ctrl is already up: the C up has no modifier, and must still go out as C.
    const up = controlKeyUpOf("c", 0, (code) => batch.holds(code));
    expect(up).toBe(CONTROL_KEY.c);
    if (up !== null) batch.key(false, up, 0);
    expect(batch.holds(CONTROL_KEY.c)).toBe(false);
    // A letter that never went down as a chord stays text.
    expect(controlKeyUpOf("c", 0, (code) => batch.holds(code))).toBeNull();
    expect(controlKeyUpOf("Enter", 0, () => false)).toBe(CONTROL_KEY.enter);
  });

  it("sends printable keys as Unicode text and shortcuts as codes", () => {
    expect(isTextKey({ key: "a", ctrlKey: false, altKey: false, metaKey: false })).toBe(true);
    expect(isTextKey({ key: "a", ctrlKey: true, altKey: false, metaKey: false })).toBe(false);
    expect(isTextKey({ key: "Shift", ctrlKey: false, altKey: false, metaKey: false })).toBe(false);
  });
});

describe("the controller's batcher", () => {
  it("coalesces pointer moves and takes at most one batch's events", () => {
    const batch = new ControlBatcher();
    batch.moveTo(1, 1, 0);
    batch.moveTo(2, 2, 0);
    batch.button(true, 1, 0, 0);
    const first = batch.take();
    expect(first[0]).toMatchObject({ kind: CONTROL_EVENT_KIND.move, x: 2, y: 2 });
    expect(first).toHaveLength(2);
    expect(batch.empty).toBe(true);
  });

  it("never puts more than 32 events in a batch", () => {
    const batch = new ControlBatcher();
    for (let index = 0; index < 40; index += 1) batch.key(true, CONTROL_KEY.enter, 0);
    expect(batch.take()).toHaveLength(32);
    expect(batch.take()).toHaveLength(8);
  });

  it("ends a batch at a press or a release, so nothing behind a tap is lost", () => {
    const batch = new ControlBatcher();
    batch.moveTo(5, 6, 0);
    batch.button(true, 1, 5, 6);
    batch.button(false, 1, 5, 6);
    batch.text("a");
    const { move, buttonDown, buttonUp, text } = CONTROL_EVENT_KIND;
    const kinds = () => batch.take().map((event) => event.kind);
    expect([kinds(), kinds(), kinds(), kinds()]).toEqual([[move, buttonDown], [buttonUp], [text], []]);
  });

  it("releases every held key and button before a blur clears the layer", () => {
    const batch = new ControlBatcher();
    batch.moveTo(5, 6, 0);
    batch.key(true, CONTROL_KEY.control, CONTROL_MODIFIER.control);
    batch.button(true, 1, 5, 6);
    batch.releaseHeld();
    const events = batch.take();
    const ups = events.filter((event) => event.kind === CONTROL_EVENT_KIND.keyUp
      || event.kind === CONTROL_EVENT_KIND.buttonUp);
    expect(ups).toHaveLength(2);
    expect(ups[0]).toMatchObject({ kind: CONTROL_EVENT_KIND.keyUp, code: CONTROL_KEY.control });
    expect(ups[1]).toMatchObject({ kind: CONTROL_EVENT_KIND.buttonUp, code: 1, x: 5, y: 6 });
    batch.releaseHeld();
    expect(batch.take()).toHaveLength(0);
  });

  it("releases a cancelled pointer where the pointer last was", () => {
    const batch = new ControlBatcher();
    batch.moveTo(7, 8, 0);
    batch.button(true, 1, 7, 8);
    batch.cancelButton(1);
    batch.take();
    const up = batch.take().find((event) => event.kind === CONTROL_EVENT_KIND.buttonUp);
    expect(up).toMatchObject({ kind: CONTROL_EVENT_KIND.buttonUp, code: 1, x: 7, y: 8 });
  });

  it("never sends half an IME composition", () => {
    expect(committedText("に", true)).toBeNull();
    expect(committedText("", false)).toBeNull();
    expect(committedText("日本", false)).toBe("日本");
  });

  it("sends committed text, one character at a time, and splits at the character bound", () => {
    const batch = new ControlBatcher();
    batch.text("héllo 🖐");
    const events = batch.take();
    expect(events.map((event) => event.text).join("")).toBe("héllo 🖐");
    expect(events.every((event) => event.kind === CONTROL_EVENT_KIND.text)).toBe(true);
    const long = new ControlBatcher();
    long.text("a".repeat(250));
    let sent = 0;
    while (!long.empty) sent += long.take().length;
    expect(sent).toBe(200);
  });

  it("releases on Escape twice", () => {
    const escape = new EscapeTwice();
    expect(escape.press(0)).toBe(false);
    expect(escape.press(500)).toBe(true);
    expect(escape.press(5_000)).toBe(false);
    expect(escape.press(5_100)).toBe(true);
  });

  it("maps a tap, a long press and two-finger scrolling", () => {
    const touch = new TouchGesture();
    touch.pointerDown(1, 10, 10, 0);
    expect(touch.pointerUp(1, 10, 10, 100)).toEqual({ kind: "click" });
    touch.pointerDown(2, 10, 10, 0);
    expect(touch.pointerUp(2, 10, 10, 900)).toEqual({ kind: "rightClick" });
    touch.pointerDown(3, 10, 10, 0);
    touch.pointerDown(4, 20, 20, 0);
    expect(touch.twoFingers).toBe(true);
    expect(touch.pointerUp(4, 20, 20, 100)).toBeNull();
  });
});
