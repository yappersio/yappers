import { describe, expect, it, vi } from "vitest";

import {
  applyAsyncTextIfCurrent,
  readPasteText,
  desktopTextActionAvailability,
  isDesktopTextEditorFacts,
  type DesktopContextTargetFacts,
} from "./desktopContextMenuModel";

const base: DesktopContextTargetFacts = {
  kind: "textarea",
  enabled: true,
  readOnly: false,
  secret: false,
  hasSelection: true,
  hasText: true,
};

describe("desktop context-menu target policy", () => {
  it.each([
    ["text input", { ...base, kind: "input", inputType: "text" }, true],
    ["password", { ...base, kind: "input", inputType: "password" }, true],
    ["textarea", base, true],
    ["contenteditable", { ...base, kind: "contenteditable" }, true],
    ["disabled editor", { ...base, enabled: false }, false],
    ["select", { ...base, kind: "select" }, false],
    ["checkbox", { ...base, kind: "input", inputType: "checkbox" }, false],
    ["blank surface", { ...base, kind: "other" }, false],
  ] as const)("classifies %s", (_name, facts, expected) => {
    expect(isDesktopTextEditorFacts(facts)).toBe(expected);
  });

  it("derives exact action state from selection, secrecy, mutability, and API capability", () => {
    expect(
      desktopTextActionAvailability(base, {
        readClipboard: true,
        writeClipboard: true,
        undo: true,
      }),
    ).toEqual({
      undo: true,
      cut: true,
      copy: true,
      paste: true,
      "select-all": true,
    });

    expect(
      desktopTextActionAvailability(
        { ...base, secret: true },
        { readClipboard: true, writeClipboard: true, undo: true },
      ),
    ).toEqual({
      undo: true,
      cut: false,
      copy: false,
      paste: true,
      "select-all": true,
    });

    expect(
      desktopTextActionAvailability(
        { ...base, readOnly: true },
        { readClipboard: true, writeClipboard: true, undo: true },
      ),
    ).toEqual({
      undo: false,
      cut: false,
      copy: true,
      paste: false,
      "select-all": true,
    });

    expect(
      desktopTextActionAvailability(
        { ...base, hasSelection: false },
        { readClipboard: false, writeClipboard: false, undo: false },
      ),
    ).toEqual({
      undo: false,
      cut: false,
      copy: false,
      paste: false,
      "select-all": true,
    });
  });
});

describe("desktop context-menu async editing", () => {
  it("applies one selected clipboard result while its session stays current", async () => {
    const apply = vi.fn();
    await expect(
      applyAsyncTextIfCurrent(
        async () => "chosen clipboard text",
        () => true,
        apply,
      ),
    ).resolves.toBe(true);
    expect(apply).toHaveBeenCalledOnce();
    expect(apply).toHaveBeenCalledWith("chosen clipboard text");
  });

  it("drops clipboard text when target becomes stale before read settles", async () => {
    let resolveRead: ((value: string) => void) | undefined;
    const read = new Promise<string>((resolve) => {
      resolveRead = resolve;
    });
    let current = true;
    const apply = vi.fn();
    const operation = applyAsyncTextIfCurrent(
      () => read,
      () => current,
      apply,
    );

    current = false;
    resolveRead?.("stale clipboard text");

    await expect(operation).resolves.toBe(false);
    expect(apply).not.toHaveBeenCalled();
  });
});

describe("the text a Paste takes", () => {
  it("prefers the host's clipboard, so a webview that denies clipboard reads still pastes", async () => {
    const web = vi.fn(async () => "from the webview");
    expect(await readPasteText(async () => "from the host", web)).toBe("from the host");
    expect(web).not.toHaveBeenCalled();
  });

  it("falls back to the webview when the host has no path, and fails loudly when neither does", async () => {
    expect(await readPasteText(async () => null, async () => "from the webview")).toBe("from the webview");
    await expect(readPasteText(async () => null, undefined)).rejects.toThrow("clipboard_unavailable");
    await expect(readPasteText(async () => null, async () => { throw new Error("denied"); })).rejects.toThrow("denied");
  });
});
