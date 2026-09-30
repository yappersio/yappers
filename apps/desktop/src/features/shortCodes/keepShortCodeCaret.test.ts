import { describe, expect, it, vi } from "vitest";

import { keepShortCodeCaret } from "./keepShortCodeCaret";
import { formatShortCodeInput } from "./shortCode";

/** A text field the tests can change, as `CaretField` names its reading side. */
interface FakeField {
  value: string;
  selectionStart: number | null;
  selectionEnd: number | null;
  isConnected: boolean;
  setSelectionRange(start: number, end: number): void;
}

/**
 * A field as the browser leaves it after a keystroke: the text and the caret the person made.
 * `reformat` is what the framework does next -- it sets the field's whole text to what the
 * formatting made of it, which puts the caret at the end.
 */
function fakeField(typed: string, caret: number) {
  const setSelectionRange = vi.fn((start: number, end: number) => {
    field.selectionStart = start;
    field.selectionEnd = end;
  });
  const field: FakeField = {
    value: typed,
    selectionStart: caret,
    selectionEnd: caret,
    isConnected: true,
    setSelectionRange,
  };
  return {
    field,
    setSelectionRange,
    reformat(kind: "friend" | "space") {
      field.value = formatShortCodeInput(field.value, kind);
      field.selectionStart = field.value.length;
      field.selectionEnd = field.value.length;
    },
  };
}

/** Lets the queued microtask run. */
async function afterTheFramework() {
  await Promise.resolve();
}

describe("keepShortCodeCaret (test round 1, B1)", () => {
  it("puts the caret back beside a character typed in the middle, after the text was set again", async () => {
    // ABCDE-FGH with an X typed after C: the field shows ABCXD-EFGH and the caret sits at the end.
    const { field, reformat, setSelectionRange } = fakeField("ABCXDE-FGH", 4);
    keepShortCodeCaret(field, () => field);
    reformat("friend");
    expect(field.selectionStart).toBe(10);
    await afterTheFramework();
    expect(setSelectionRange).toHaveBeenCalledWith(4, 4);
    expect([field.selectionStart, field.selectionEnd]).toEqual([4, 4]);
  });

  it("puts the caret back where a character was deleted from the middle", async () => {
    const { field, reformat, setSelectionRange } = fakeField("ABDE-FGHJK", 2);
    keepShortCodeCaret(field, () => field);
    reformat("friend");
    await afterTheFramework();
    expect(setSelectionRange).toHaveBeenCalledWith(2, 2);
  });

  it("does it also when the text did not change and the framework only restored it", async () => {
    // A space typed inside a group shows as nothing: the text is what it was, the caret is at the end.
    const { field, reformat, setSelectionRange } = fakeField("AB CD", 3);
    keepShortCodeCaret(field, () => field);
    reformat("friend");
    expect(field.value).toBe("ABCD");
    await afterTheFramework();
    expect(setSelectionRange).toHaveBeenCalledWith(2, 2);
  });

  it("leaves a caret that is right alone: typing at the end sets nothing", async () => {
    const { field, reformat, setSelectionRange } = fakeField("ABCDEF", 6);
    keepShortCodeCaret(field, () => field);
    reformat("friend");
    expect(field.value).toBe("ABCDE-F");
    await afterTheFramework();
    // The caret is at the end of the reformatted text, after the F: where it belongs.
    expect(setSelectionRange).not.toHaveBeenCalled();
  });

  it("does not move the caret of a field the person has left", async () => {
    const { field, reformat, setSelectionRange } = fakeField("ABCXDE-FGH", 4);
    keepShortCodeCaret(field, () => null);
    reformat("friend");
    await afterTheFramework();
    expect(setSelectionRange).not.toHaveBeenCalled();
  });

  it("does not touch a field that left the page meanwhile", async () => {
    const { field, reformat, setSelectionRange } = fakeField("ABCXDE-FGH", 4);
    keepShortCodeCaret(field, () => field);
    reformat("friend");
    field.isConnected = false;
    await afterTheFramework();
    expect(setSelectionRange).not.toHaveBeenCalled();
  });

  it("does nothing for a field that reports no caret", async () => {
    const { field, setSelectionRange } = fakeField("ABC", 3);
    field.selectionStart = null;
    keepShortCodeCaret(field, () => field);
    await afterTheFramework();
    expect(setSelectionRange).not.toHaveBeenCalled();
  });

  it("keeps a long invite's caret where the browser left it", async () => {
    const invite = "hubinvite1:AbCdEfGh";
    const { field, setSelectionRange } = fakeField(invite, 4);
    keepShortCodeCaret(field, () => field);
    // The formatting leaves a long invite as typed; the framework sets nothing, the caret stays.
    field.value = formatShortCodeInput(field.value, "space");
    await afterTheFramework();
    expect(field.value).toBe(invite);
    expect(setSelectionRange).not.toHaveBeenCalled();
  });

  it("moves the caret once, however long the framework takes to settle", async () => {
    const { field, reformat, setSelectionRange } = fakeField("ABCXDE-FGH", 4);
    keepShortCodeCaret(field, () => field);
    reformat("friend");
    await afterTheFramework();
    await afterTheFramework();
    expect(setSelectionRange).toHaveBeenCalledTimes(1);
  });
});
