import { describe, expect, it } from "vitest";

import {
  chatStripWidth,
  effectiveLayout,
  layoutActions,
  readChatShown,
  readYappLayout,
  writeChatShown,
  writeYappLayout,
} from "./webxdcLayout";

function memory() {
  const held = new Map<string, string>();
  return {
    getItem: (key: string) => held.get(key) ?? null,
    setItem: (key: string, value: string) => void held.set(key, value),
  };
}

describe("a Yapp's layout", () => {
  it("opens beside the chat until the person picks another, then remembers it per Yapp", () => {
    const store = memory();
    expect(readYappLayout("a", store)).toBe("chat");
    writeYappLayout("a", "focus", store);
    writeYappLayout("b", "full", store);
    expect(readYappLayout("a", store)).toBe("focus");
    expect(readYappLayout("b", store)).toBe("full");
  });

  it("ignores a stored value it does not know, and storage that fails", () => {
    const store = memory();
    store.setItem("hub.webxdc.layout.a", "cinema");
    expect(readYappLayout("a", store)).toBe("chat");
    const broken = {
      getItem: () => {
        throw new Error("blocked");
      },
      setItem: () => {
        throw new Error("blocked");
      },
    };
    expect(readYappLayout("a", broken)).toBe("chat");
    expect(() => writeYappLayout("a", "full", broken)).not.toThrow();
    expect(readChatShown("dm:x", broken)).toBe(true);
  });

  it("is always full screen on a phone-sized window", () => {
    expect(effectiveLayout("chat", 375)).toBe("full");
    expect(effectiveLayout("focus", 375)).toBe("full");
    expect(effectiveLayout("focus", 1280)).toBe("focus");
    expect(effectiveLayout("chat", 1280)).toBe("chat");
  });

  it("toggles focus and full screen from the header", () => {
    expect(layoutActions("chat")).toEqual({ focus: "focus", full: "full" });
    expect(layoutActions("focus")).toEqual({ focus: "chat", full: "full" });
    expect(layoutActions("full")).toEqual({ focus: "focus", full: "focus" });
    // Owner bug 2026-12-04: leaving full screen goes back to the layout it was entered from.
    expect(layoutActions("full", "chat")).toEqual({ focus: "focus", full: "chat" });
    expect(layoutActions("full", "focus")).toEqual({ focus: "focus", full: "focus" });
    expect(layoutActions("chat", "chat")).toEqual({ focus: "focus", full: "full" });
  });
});

describe("the chat beside a focused Yapp", () => {
  it("is shown until the person hides it, and remembered per chat", () => {
    const store = memory();
    expect(readChatShown("space:a:b", store)).toBe(true);
    writeChatShown("space:a:b", false, store);
    expect(readChatShown("space:a:b", store)).toBe(false);
    expect(readChatShown("space:a:c", store)).toBe(true);
    writeChatShown("space:a:b", true, store);
    expect(readChatShown("space:a:b", store)).toBe(true);
  });

  it("is a strip of 300 to 400 pixels", () => {
    expect(chatStripWidth(600)).toBe(300);
    expect(chatStripWidth(1200)).toBe(360);
    expect(chatStripWidth(2400)).toBe(400);
  });
});
