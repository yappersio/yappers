import { describe, expect, it } from "vitest";

import {
  LONG_TEXT_CHARS,
  LONG_TEXT_FILE_NAME,
  draftAfterPaste,
  pastedFileName,
  routePaste,
  type PastedFileFacts,
} from "./pasteModel";

const PNG: PastedFileFacts = { name: "image.png", type: "image/png", size: 1_000 };
const PDF: PastedFileFacts = { name: "report.pdf", type: "application/pdf", size: 5_000 };

function facts(overrides: Partial<Parameters<typeof routePaste>[0]> = {}) {
  return { files: [], text: "", value: "", selectionStart: 0, selectionEnd: 0, ...overrides };
}

describe("the draft a paste would make", () => {
  it("replaces the selection with the text", () => {
    expect(draftAfterPaste("hello world", "brave ", 6, 6)).toBe("hello brave world");
    expect(draftAfterPaste("hello world", "there", 6, 11)).toBe("hello there");
    expect(draftAfterPaste("", "x", 0, 0)).toBe("x");
  });

  it("clamps a selection that no longer fits the value", () => {
    expect(draftAfterPaste("abc", "X", 10, 20)).toBe("abcX");
    expect(draftAfterPaste("abc", "X", -5, 1)).toBe("Xbc");
    expect(draftAfterPaste("abc", "X", 2, 1)).toBe("abXc");
  });
});

describe("where a paste goes", () => {
  it("adds a pasted picture or file to the tray, whatever else the clipboard holds of the file", () => {
    expect(routePaste(facts({ files: [PNG] }), true)).toEqual({ kind: "files", files: [PNG] });
    expect(routePaste(facts({ files: [PNG, PDF] }), true)).toEqual({ kind: "files", files: [PNG, PDF] });
    // A file copied in a file manager may come with its path as text.
    expect(routePaste(facts({ files: [PDF], text: "C:\\Users\\Deniz\\report.pdf" }), true).kind).toBe("files");
    // A picture copied from a web page comes with markup, not plain text.
    expect(routePaste(facts({ files: [PNG], text: "" }), true).kind).toBe("files");
  });

  it("pastes the text of a spreadsheet or a document, which comes with a picture of its cells", () => {
    expect(routePaste(facts({ files: [PNG], text: "a\tb\n1\t2" }), true).kind).toBe("text");
    // But not when a file that is no picture is there too.
    expect(routePaste(facts({ files: [PNG, PDF], text: "a\tb" }), true).kind).toBe("files");
  });

  it("lets the field paste a text that keeps the draft short", () => {
    expect(routePaste(facts({ text: "hello" }), true)).toEqual({ kind: "text" });
    expect(routePaste(facts({ text: "x".repeat(LONG_TEXT_CHARS) }), true)).toEqual({ kind: "text" });
    expect(routePaste(facts({}), true)).toEqual({ kind: "text" });
  });

  it("asks when the paste takes the draft over the threshold", () => {
    const text = "y".repeat(LONG_TEXT_CHARS + 1);
    const route = routePaste(facts({ text }), true);
    expect(route).toEqual({ kind: "long-text", text, next: text });
    // A short draft and a paste that only together pass it.
    const value = "z".repeat(1_900);
    const paste = facts({ value, text: "w".repeat(150), selectionStart: 1_900, selectionEnd: 1_900 });
    const together = routePaste(paste, true);
    expect(together.kind).toBe("long-text");
    if (together.kind === "long-text") expect(together.next).toHaveLength(2_050);
  });

  it("counts what the paste replaces", () => {
    const value = "z".repeat(1_990);
    // Replacing a big selection with a small text leaves the draft short.
    const paste = facts({ value, text: "w".repeat(100), selectionStart: 0, selectionEnd: 1_990 });
    expect(routePaste(paste, true).kind).toBe("text");
  });

  it("does not ask again for a small paste into a draft kept as text, but asks for a long one", () => {
    const value = "k".repeat(LONG_TEXT_CHARS + 500);
    const at = value.length;
    const small = facts({ value, text: "small", selectionStart: at, selectionEnd: at });
    expect(routePaste(small, true).kind).toBe("text");
    const big = facts({ value, text: "b".repeat(LONG_TEXT_CHARS + 1), selectionStart: at, selectionEnd: at });
    expect(routePaste(big, true).kind).toBe("long-text");
  });

  it("never asks where a file cannot be sent (an edit)", () => {
    const text = "y".repeat(LONG_TEXT_CHARS * 3);
    expect(routePaste(facts({ text }), false)).toEqual({ kind: "text" });
  });

  it("names the file a long text is sent as", () => {
    expect(LONG_TEXT_FILE_NAME).toBe("message.txt");
  });
});

describe("the name a pasted file goes by", () => {
  it("is its own name", () => {
    expect(pastedFileName({ name: "  holiday.jpg ", type: "image/jpeg" })).toBe("holiday.jpg");
  });

  it("is made from its type when the clipboard gave none", () => {
    expect(pastedFileName({ name: "", type: "image/png" })).toBe("image.png");
    expect(pastedFileName({ name: " ", type: "image/JPEG" })).toBe("image.jpg");
    expect(pastedFileName({ name: "", type: "application/pdf" })).toBe("pasted.pdf");
    expect(pastedFileName({ name: "", type: "image/x-unknown" })).toBe("image-file");
    expect(pastedFileName({ name: "", type: "" })).toBe("pasted-file");
  });
});
