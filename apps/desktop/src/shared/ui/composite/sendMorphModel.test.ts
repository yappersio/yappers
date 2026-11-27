import { describe, expect, it } from "vitest";

import {
  canActivate,
  counterView,
  expireHold,
  initialSendTrack,
  inputMaxLength,
  isCancelKey,
  isEditLastKey,
  isImeKey,
  isSubmitKey,
  sendLabelKey,
  sendPhase,
  trackSendState,
  utf8Length,
  type ComposerSendState,
  type ComposerKey,
  type SendPhaseInput,
} from "./sendMorphModel";

const base: SendPhaseInput = {
  sendState: "idle",
  hasContent: false,
  confirmedHolding: false,
  editedSinceFailure: false,
  overLimit: false,
};

function key(overrides: Partial<ComposerKey>): ComposerKey {
  return {
    key: "Enter",
    shiftKey: false,
    ctrlKey: false,
    altKey: false,
    metaKey: false,
    isComposing: false,
    keyCode: 13,
    ...overrides,
  };
}

describe("sendPhase", () => {
  it("is empty without content and ready with it", () => {
    expect(sendPhase(base)).toBe("empty");
    expect(sendPhase({ ...base, hasContent: true })).toBe("ready");
  });

  it("stays empty over the limit", () => {
    expect(sendPhase({ ...base, hasContent: true, overLimit: true })).toBe("empty");
  });

  it("shows sending while the owner sends, whatever else holds", () => {
    expect(sendPhase({ ...base, sendState: "sending", confirmedHolding: true })).toBe("sending");
  });

  it("holds the check after a confirmed send, then returns to empty", () => {
    expect(sendPhase({ ...base, sendState: "confirmed", confirmedHolding: true })).toBe("confirmed");
    expect(sendPhase({ ...base, sendState: "confirmed" })).toBe("empty");
    expect(sendPhase({ ...base, sendState: "idle", confirmedHolding: true })).toBe("confirmed");
  });

  it("gives the hold up to a new draft, which can be sent at once", () => {
    const phase = sendPhase({ ...base, sendState: "confirmed", confirmedHolding: true, hasContent: true });
    expect(phase).toBe("ready");
    expect(canActivate(phase, false)).toBe(true);
  });

  it("shows failed until the draft changes", () => {
    expect(sendPhase({ ...base, sendState: "failed", hasContent: true })).toBe("failed");
    expect(sendPhase({ ...base, sendState: "failed", hasContent: true, editedSinceFailure: true })).toBe("ready");
  });
});

describe("canActivate", () => {
  it("sends when ready and retries when failed", () => {
    expect(canActivate("ready", false)).toBe(true);
    expect(canActivate("failed", false)).toBe(true);
  });

  it("ignores activation while empty, sending, confirmed or read-only", () => {
    expect(canActivate("empty", false)).toBe(false);
    expect(canActivate("sending", false)).toBe(false);
    expect(canActivate("confirmed", false)).toBe(false);
    expect(canActivate("ready", true)).toBe(false);
  });
});

describe("sendLabelKey", () => {
  it("names the control per phase and mode", () => {
    expect(sendLabelKey("ready", false)).toBe("send");
    expect(sendLabelKey("empty", true)).toBe("saveEdit");
    expect(sendLabelKey("sending", true)).toBe("sending");
    expect(sendLabelKey("confirmed", false)).toBe("sent");
    expect(sendLabelKey("failed", false)).toBe("retry");
  });
});

describe("keys", () => {
  it("submits on a plain Enter", () => {
    expect(isSubmitKey(key({}))).toBe(true);
  });

  it("never submits while an IME composes", () => {
    expect(isSubmitKey(key({ isComposing: true }))).toBe(false);
    expect(isSubmitKey(key({ keyCode: 229 }))).toBe(false);
  });

  it("treats WebKit's keyCode 229 as composing even when isComposing is false", () => {
    expect(isImeKey({ isComposing: false, keyCode: 229 })).toBe(true);
    expect(isImeKey({ isComposing: true, keyCode: 27 })).toBe(true);
    expect(isImeKey({ isComposing: false, keyCode: 27 })).toBe(false);
  });

  it("leaves Shift+Enter and modified Enter to the editor", () => {
    expect(isSubmitKey(key({ shiftKey: true }))).toBe(false);
    expect(isSubmitKey(key({ ctrlKey: true }))).toBe(false);
    expect(isSubmitKey(key({ altKey: true }))).toBe(false);
    expect(isSubmitKey(key({ key: "a" }))).toBe(false);
  });

  it("edits the last message on Up only in an empty composer", () => {
    expect(isEditLastKey(key({ key: "ArrowUp" }), true)).toBe(true);
    expect(isEditLastKey(key({ key: "ArrowUp" }), false)).toBe(false);
    expect(isEditLastKey(key({ key: "ArrowUp", shiftKey: true }), true)).toBe(false);
    expect(isEditLastKey(key({ key: "ArrowUp", isComposing: true }), true)).toBe(false);
  });

  it("cancels on Escape unless the IME is composing", () => {
    expect(isCancelKey(key({ key: "Escape" }))).toBe(true);
    expect(isCancelKey(key({ key: "Escape", isComposing: true }))).toBe(false);
  });
});

describe("counterView", () => {
  it("is hidden without a counter rule", () => {
    expect(counterView("hello", 4000, undefined).visible).toBe(false);
  });

  it("shows a character counter from its threshold", () => {
    expect(counterView("x".repeat(3599), 4000, { showFrom: 3600 }).visible).toBe(false);
    expect(counterView("x".repeat(3712), 4000, { showFrom: 3600 })).toEqual({
      visible: true,
      value: 3712,
      max: 4000,
      over: false,
    });
  });

  it("always shows a byte counter and flags the limit", () => {
    expect(counterView("", 10, { bytes: true })).toMatchObject({ visible: true, value: 0 });
    // A character counter counts code points: an emoji is one character, not two UTF-16 units.
    expect(counterView("\u{1f600}".repeat(10), 10, { showFrom: 5 })).toMatchObject({ value: 10, over: false });
    expect(counterView("\u{1f600}".repeat(11), 10, { showFrom: 5 })).toMatchObject({ value: 11, over: true });
    expect(counterView("\u011f".repeat(6), 10, { bytes: true })).toMatchObject({ value: 12, over: true });
  });

  it("holds a character counter to its byte bound too, while it counts characters", () => {
    const counter = { showFrom: 5, maxBytes: 12 };
    // At the byte bound: six two-byte letters count as six, and twelve bytes still fit.
    expect(counterView("\u015f".repeat(6), 10, counter)).toEqual({ visible: true, value: 6, max: 10, over: false });
    // Over the bytes within the characters: three emoji are twelve bytes, four are sixteen.
    expect(counterView("\u{1f600}".repeat(3), 10, counter)).toMatchObject({ value: 3, over: false });
    expect(counterView("\u{1f600}".repeat(4), 10, counter)).toEqual({ visible: false, value: 4, max: 10, over: true });
    // Over the characters within the bytes.
    expect(counterView("x".repeat(11), 10, { showFrom: 5, maxBytes: 100 })).toMatchObject({ value: 11, over: true });
  });

  it("never compares bytes with a character limit", () => {
    // 2,001 Turkish letters are 4,002 bytes and well within 4,000 characters.
    expect(counterView("\u015f".repeat(2_001), 4_000, { showFrom: 3_600 })).toMatchObject({ value: 2_001, over: false });
  });

  it("counts UTF-8 bytes", () => {
    expect(utf8Length("abc")).toBe(3);
    expect(utf8Length("\u015f")).toBe(2);
    expect(utf8Length("\u{1F600}")).toBe(4);
  });
});

describe("the send track", () => {
  function run(states: ComposerSendState[], draft = "") {
    return states.reduce((track, state) => trackSendState(track, state, draft), initialSendTrack("idle"));
  }

  it.each<[string, ComposerSendState[], boolean]>([
    ["sending does not hold", ["sending"], false],
    ["confirmed holds", ["sending", "confirmed"], true],
    ["leaving confirmed early keeps the hold for its own timer", ["sending", "confirmed", "idle"], true],
    ["a new send ends the hold", ["sending", "confirmed", "idle", "sending"], false],
    ["failed does not hold", ["sending", "failed"], false],
  ])("%s", (_name, states, holding) => {
    expect(run(states).holding).toBe(holding);
  });

  it("never sticks: the hold timer ends a hold the owner left early", () => {
    const track = run(["sending", "confirmed", "idle"]);
    const expired = expireHold(track, track.holdSerial);
    expect(expired.holding).toBe(false);
    expect(sendPhase({ ...base, confirmedHolding: expired.holding, hasContent: true })).toBe("ready");
  });

  it("lets a stale timer pass a newer hold by", () => {
    const first = run(["sending", "confirmed", "sending", "confirmed"]);
    expect(expireHold(first, first.holdSerial - 1).holding).toBe(true);
  });

  it("remembers the draft at the moment of failure only", () => {
    expect(run(["sending", "failed"], "hello").failedValue).toBe("hello");
    expect(run(["sending", "failed", "sending"], "hello").failedValue).toBeNull();
  });

  it("is unchanged by a repeated report", () => {
    const track = run(["sending"]);
    expect(trackSendState(track, "sending", "x")).toBe(track);
  });
});

describe("limits without a counter", () => {
  it("still limits characters", () => {
    expect(counterView("x".repeat(11), 10, undefined)).toEqual({ visible: false, value: 11, max: 10, over: true });
    expect(inputMaxLength(10, undefined)).toBe(10);
    expect(inputMaxLength(10, { showFrom: 5 })).toBeUndefined();
    expect(inputMaxLength(10, { bytes: true })).toBeUndefined();
  });
});
