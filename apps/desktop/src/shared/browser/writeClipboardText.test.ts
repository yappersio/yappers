import { afterEach, describe, expect, it, vi } from "vitest";

import { writeClipboardText } from "./writeClipboardText";

class DeferredClipboardItem {
  constructor(readonly data: Record<string, Promise<Blob>>) {}
}

afterEach(() => vi.unstubAllGlobals());

describe("writeClipboardText", () => {
  it("starts a deferred diagnostics write before the click loses activation", async () => {
    let resolve!: (value: string) => void;
    const reading = new Promise<string>((done) => { resolve = done; });
    let active = true;
    let copied = "";
    const write = vi.fn(async (items: DeferredClipboardItem[]) => {
      if (!active) throw new Error("NotAllowedError");
      copied = await (await items[0].data["text/plain"]).text();
    });
    vi.stubGlobal("ClipboardItem", DeferredClipboardItem);
    vi.stubGlobal("navigator", { clipboard: { write, writeText: vi.fn() } });

    const result = writeClipboardText(() => reading);
    expect(write).toHaveBeenCalledTimes(1);
    active = false;
    resolve("fresh diagnostics");
    expect(await result).toBe(true);
    expect(copied).toBe("fresh diagnostics");
  });

  it("writes ready text immediately without requiring ClipboardItem", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("ClipboardItem", undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    const result = writeClipboardText("code");
    expect(writeText).toHaveBeenCalledWith("code");
    expect(await result).toBe(true);
  });

  it("leaves the clipboard untouched when an async action is cancelled", async () => {
    let copied = "previous text";
    vi.stubGlobal("ClipboardItem", DeferredClipboardItem);
    vi.stubGlobal("navigator", { clipboard: {
      write: async (items: DeferredClipboardItem[]) => {
        copied = await (await items[0].data["text/plain"]).text();
      },
    } });
    expect(await writeClipboardText(async () => null)).toBe(false);
    expect(copied).toBe("previous text");
  });

  it("propagates permission and diagnostics read failures", async () => {
    vi.stubGlobal("ClipboardItem", DeferredClipboardItem);
    const denied = new Error("NotAllowedError");
    vi.stubGlobal("navigator", { clipboard: { write: vi.fn().mockRejectedValue(denied) } });
    await expect(writeClipboardText(async () => "report")).rejects.toBe(denied);

    const failedRead = new Error("read failed");
    vi.stubGlobal("navigator", { clipboard: {
      write: async (items: DeferredClipboardItem[]) => { await items[0].data["text/plain"]; },
    } });
    await expect(writeClipboardText(async () => { throw failedRead; })).rejects.toBe(failedRead);
  });

  it("uses writeText after reading when deferred clipboard writes are unavailable", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("ClipboardItem", undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    expect(await writeClipboardText(async () => "report")).toBe(true);
    expect(writeText).toHaveBeenCalledWith("report");
    expect(await writeClipboardText(async () => null)).toBe(false);
    expect(writeText).toHaveBeenCalledTimes(1);
  });
});
