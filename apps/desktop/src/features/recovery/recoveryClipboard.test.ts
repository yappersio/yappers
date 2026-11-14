import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  CLIPBOARD_CLEAR_MS,
  FOCUS_GRACE_MS,
  createRecoveryClipboard,
  type ClipboardLike,
  type RecoveryClipboard,
} from "./recoveryClipboard";

// A made-up phrase: assertions compare it and answer true or false, so a failing test never prints it.
const PHRASE = "one two three four five six seven eight nine ten eleven twelve";
const OTHER = "a line copied from somewhere else";

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

/** A clipboard whose reads and writes can be refused, as a webview's are while its window is away. */
function fakeClipboard() {
  const state = { text: "", readable: true, writable: true, reads: 0, writes: 0 };
  const clipboard: ClipboardLike = {
    async writeText(text) {
      if (!state.writable) throw new Error("the window is not in front");
      state.writes += 1;
      state.text = text;
    },
    async readText() {
      state.reads += 1;
      if (!state.readable) throw new Error("the window is not in front");
      return state.text;
    },
  };
  return { state, clipboard };
}

/** A window that comes to the front when the test says so. */
function fakeFocus() {
  const waits: { callback(): void; stopped: boolean }[] = [];
  return {
    waits,
    whenFocused(callback: () => void) {
      const wait = { callback, stopped: false };
      waits.push(wait);
      return () => {
        wait.stopped = true;
      };
    },
    /** The window comes back: every wait that is still on calls back. */
    comeBack() {
      for (const wait of waits) if (!wait.stopped) wait.callback();
    },
    open() {
      return waits.filter((wait) => !wait.stopped).length;
    },
  };
}

function setup() {
  const { state, clipboard } = fakeClipboard();
  const focus = fakeFocus();
  const recovery: RecoveryClipboard = createRecoveryClipboard({
    clipboard: () => clipboard,
    whenFocused: focus.whenFocused,
  });
  const holds = (phrase: string) => state.text === phrase;
  return { state, focus, recovery, holds };
}

describe("Copy (test round 1, J)", () => {
  it("puts the phrase on the clipboard and takes it off after 60 seconds", async () => {
    expect(CLIPBOARD_CLEAR_MS).toBe(60_000);
    const { recovery, holds } = setup();
    await expect(recovery.copy(PHRASE)).resolves.toBe("copied");
    expect(holds(PHRASE)).toBe(true);
    expect(recovery.waiting()).toBe(true);
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS - 1);
    expect(holds(PHRASE)).toBe(true);
    await vi.advanceTimersByTimeAsync(1);
    expect(holds("")).toBe(true);
    expect(recovery.waiting()).toBe(false);
  });

  it("copies through the host's exclusion hint and leaves the web clipboard alone", async () => {
    const { state, clipboard } = fakeClipboard();
    const hostCopy = vi.fn(async () => "copied" as const);
    const recovery = createRecoveryClipboard({ clipboard: () => clipboard, hostCopy });
    await expect(recovery.copy(PHRASE)).resolves.toBe("copied");
    expect(hostCopy).toHaveBeenCalledWith(PHRASE);
    expect(state.writes).toBe(0);
    // The host clears its own copy after a minute; no webview timer is armed.
    expect(recovery.waiting()).toBe(false);
  });

  it("uses the webview when the host has no hinted clipboard path", async () => {
    const { state, clipboard } = fakeClipboard();
    const hostCopy = vi.fn(async () => "unsupported" as const);
    const recovery = createRecoveryClipboard({ clipboard: () => clipboard, hostCopy });
    await expect(recovery.copy(PHRASE)).resolves.toBe("copied");
    expect(state.writes).toBe(1);
    expect(state.text).toBe(PHRASE);
    expect(recovery.waiting()).toBe(true);
  });

  it("does not fall back to an unhinted copy when the host's write failed", async () => {
    const { state, clipboard } = fakeClipboard();
    const hostCopy = vi.fn(async () => "failed" as const);
    const recovery = createRecoveryClipboard({ clipboard: () => clipboard, hostCopy });
    await expect(recovery.copy(PHRASE)).resolves.toBe("failed");
    expect(state.writes).toBe(0);
    expect(recovery.waiting()).toBe(false);
  });

  it("leaves the clipboard alone when it holds something else by then", async () => {
    const { state, recovery, holds } = setup();
    await recovery.copy(PHRASE);
    state.text = OTHER;
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS);
    expect(holds(OTHER)).toBe(true);
    expect(state.writes).toBe(1);
    expect(recovery.waiting()).toBe(false);
  });

  it("clears the phrase however the other program broke its lines", async () => {
    const { state, recovery, holds } = setup();
    await recovery.copy(PHRASE);
    state.text = `${PHRASE.split(" ").join("\r\n")}\r\n`;
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS);
    expect(holds("")).toBe(true);
  });

  it("starts the minute again when the phrase is copied again", async () => {
    const { recovery, holds } = setup();
    await recovery.copy(PHRASE);
    await vi.advanceTimersByTimeAsync(30_000);
    await recovery.copy(PHRASE);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(holds(PHRASE)).toBe(true);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(holds("")).toBe(true);
  });

  it("says it failed, arms nothing and keeps the last wait when the clipboard refuses", async () => {
    const { state, recovery, holds } = setup();
    await recovery.copy(PHRASE);
    state.writable = false;
    await expect(recovery.copy("another phrase")).resolves.toBe("failed");
    state.writable = true;
    expect(holds(PHRASE)).toBe(true);
    expect(recovery.waiting()).toBe(true);
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS);
    expect(holds("")).toBe(true);

    const fresh = setup();
    fresh.state.writable = false;
    await expect(fresh.recovery.copy(PHRASE)).resolves.toBe("failed");
    expect(fresh.recovery.waiting()).toBe(false);
  });

  it("says it failed where the page has no clipboard", async () => {
    const recovery = createRecoveryClipboard({ clipboard: () => undefined });
    await expect(recovery.copy(PHRASE)).resolves.toBe("failed");
    expect(recovery.waiting()).toBe(false);
    recovery.watch(PHRASE);
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS);
    expect(recovery.waiting()).toBe(false);
  });

  it("does not wipe a copy made while it was reading the clipboard", async () => {
    const { state, clipboard } = fakeClipboard();
    let release: (() => void) | null = null;
    const slow: ClipboardLike = {
      writeText: clipboard.writeText,
      readText: () =>
        new Promise((resolve) => {
          release = () => resolve(state.text);
        }),
    };
    const recovery = createRecoveryClipboard({ clipboard: () => slow });
    await recovery.copy(PHRASE);
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS);
    // The first clear is reading. The phrase is copied again, and only then does the read answer.
    await recovery.copy(PHRASE);
    (release as (() => void) | null)?.();
    await vi.advanceTimersByTimeAsync(0);
    expect(state.text === PHRASE).toBe(true);
    expect(recovery.waiting()).toBe(true);
  });
});

describe("a clear while the window is away", () => {
  it("waits for the window and clears once it is back", async () => {
    expect(FOCUS_GRACE_MS).toBe(10 * 60_000);
    const { state, focus, recovery, holds } = setup();
    await recovery.copy(PHRASE);
    state.readable = false;
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS);
    expect(holds(PHRASE)).toBe(true);
    expect(recovery.waiting()).toBe(true);
    expect(focus.open()).toBe(1);
    state.readable = true;
    focus.comeBack();
    await vi.advanceTimersByTimeAsync(0);
    expect(holds("")).toBe(true);
    expect(recovery.waiting()).toBe(false);
  });

  it("leaves what else was copied meanwhile when the window is back", async () => {
    const { state, focus, recovery, holds } = setup();
    await recovery.copy(PHRASE);
    state.readable = false;
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS);
    state.text = OTHER;
    state.readable = true;
    focus.comeBack();
    await vi.advanceTimersByTimeAsync(0);
    expect(holds(OTHER)).toBe(true);
    expect(recovery.waiting()).toBe(false);
  });

  it("lets go after ten minutes without the window, and stops listening for it", async () => {
    const { state, focus, recovery, holds } = setup();
    await recovery.copy(PHRASE);
    state.readable = false;
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS);
    expect(focus.open()).toBe(1);
    await vi.advanceTimersByTimeAsync(FOCUS_GRACE_MS);
    expect(focus.open()).toBe(0);
    expect(recovery.waiting()).toBe(false);
    expect(holds(PHRASE)).toBe(true);
  });

  it("tries once more, not for ever, when the window is back but the clipboard still refuses", async () => {
    const { state, focus, recovery } = setup();
    await recovery.copy(PHRASE);
    state.readable = false;
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS);
    focus.comeBack();
    await vi.advanceTimersByTimeAsync(0);
    expect(recovery.waiting()).toBe(false);
    expect(focus.waits).toHaveLength(1);
    expect(state.reads).toBe(2);
  });

  it("forgets the wait of an older phrase when a new one is copied", async () => {
    const { state, focus, recovery, holds } = setup();
    await recovery.copy(PHRASE);
    state.readable = false;
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS);
    expect(focus.open()).toBe(1);
    state.readable = true;
    await recovery.copy(PHRASE);
    expect(focus.open()).toBe(0);
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS);
    expect(holds("")).toBe(true);
  });
});

describe("watch: the words copied with the keyboard", () => {
  it("clears a selection the person copied, the same way", async () => {
    const { state, recovery, holds } = setup();
    state.text = PHRASE.split(" ").join("\n");
    recovery.watch(PHRASE.split(" ").join("\n"));
    expect(recovery.waiting()).toBe(true);
    await vi.advanceTimersByTimeAsync(CLIPBOARD_CLEAR_MS);
    expect(holds("")).toBe(true);
  });

  it("arms nothing for an empty selection", async () => {
    const { recovery } = setup();
    recovery.watch("");
    recovery.watch("  \n ");
    expect(recovery.waiting()).toBe(false);
  });

  it("takes over from a button copy, and a button copy from it", async () => {
    const { state, recovery, holds } = setup();
    await recovery.copy(PHRASE);
    await vi.advanceTimersByTimeAsync(20_000);
    state.text = "eleven twelve";
    recovery.watch("eleven twelve");
    // The first phrase's clear is gone: at its minute the clipboard is not touched.
    await vi.advanceTimersByTimeAsync(40_000);
    expect(holds("eleven twelve")).toBe(true);
    await vi.advanceTimersByTimeAsync(20_000);
    expect(holds("")).toBe(true);
  });
});
