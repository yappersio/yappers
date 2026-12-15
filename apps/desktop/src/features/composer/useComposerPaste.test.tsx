import type { ClipboardEvent } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { confirmQueue } from "../../shared/ui/overlay/useConfirm";

import type { AddOutcome, PastedSource } from "./composerFiles";
import { LONG_TEXT_CHARS } from "./pasteModel";
import { longTextPreview, useComposerPaste, type ComposerPasteOptions } from "./useComposerPaste";

type Handler = (event: ClipboardEvent<HTMLTextAreaElement>) => void;

/** The hook's handler for `options`, taken out of one render (it is not tied to a DOM). */
function handlerFor(options: ComposerPasteOptions, locale: "en" | "tr" = "en"): Handler {
  let handler: Handler | null = null;
  function Probe() {
    handler = useComposerPaste(options);
    return null;
  }
  renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <Probe />
    </I18nProvider>,
  );
  expect(handler).not.toBeNull();
  return handler as unknown as Handler;
}

/** A paste event carrying `text` and `files`, the selection at `start` to `end`. */
function pasteEvent({
  text = "",
  files = [],
  start = 0,
  end = start,
}: {
  text?: string;
  files?: readonly Partial<File>[];
  start?: number;
  end?: number;
}) {
  let prevented = false;
  const event = {
    clipboardData: { files, getData: (type: string) => (type === "text/plain" ? text : "") },
    currentTarget: { selectionStart: start, selectionEnd: end },
    preventDefault: () => {
      prevented = true;
    },
  } as unknown as ClipboardEvent<HTMLTextAreaElement>;
  return { event, prevented: () => prevented };
}

/** A Space composer's paste options (4,000 characters), with the calls it makes recorded. */
function options(overrides: Partial<ComposerPasteOptions> = {}) {
  const addFiles = vi.fn<(files: PastedSource[]) => Promise<AddOutcome>>(() =>
    Promise.resolve({ kind: "added" }),
  );
  const setValue = vi.fn<(next: string) => void>();
  const edit = vi.fn<(next: string, caret: number) => void>();
  const value: ComposerPasteOptions = {
    value: "",
    setValue,
    edit,
    maxLength: 4_000,
    counter: { showFrom: 3_600 },
    limitLabel: "4,000 characters",
    longText: true,
    addFiles,
    ...overrides,
  };
  return { options: value, addFiles, setValue, edit };
}

const LONG = "x".repeat(LONG_TEXT_CHARS + 500);

/** The prompt on screen, or a failure. */
function prompt() {
  const head = confirmQueue.head();
  expect(head, "a prompt is open").not.toBeNull();
  return head as NonNullable<typeof head>;
}

/** Lets the paste handler's promises run. */
async function settled() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

afterEach(() => confirmQueue.drain());

describe("a paste of files", () => {
  it("goes to the tray, and the field pastes nothing", () => {
    const { options: opts, addFiles } = options();
    const file = { name: "shot.png", type: "image/png", size: 1_200 };
    const { event, prevented } = pasteEvent({ files: [file] });
    handlerFor(opts)(event);
    expect(prevented()).toBe(true);
    expect(addFiles).toHaveBeenCalledTimes(1);
    const [sources] = addFiles.mock.calls[0];
    expect(sources.map((source) => [source.name, source.type, source.size])).toEqual([["shot.png", "image/png", 1_200]]);
    expect(confirmQueue.head()).toBeNull();
  });
});

describe("a paste of text", () => {
  it("is the field's own while the draft stays under 2,000 characters", () => {
    const { options: opts, addFiles, edit } = options({ value: "hello " });
    const { event, prevented } = pasteEvent({ text: "world", start: 6 });
    handlerFor(opts)(event);
    expect(prevented()).toBe(false);
    expect(addFiles).not.toHaveBeenCalled();
    expect(edit).not.toHaveBeenCalled();
    expect(confirmQueue.head()).toBeNull();
  });

  it("is the field's own where a file cannot be sent (an edit)", () => {
    const { options: opts } = options({ longText: false });
    const { event, prevented } = pasteEvent({ text: LONG });
    handlerFor(opts)(event);
    expect(prevented()).toBe(false);
    expect(confirmQueue.head()).toBeNull();
  });

  it("asks before a long text is pasted: as message.txt or kept as text", () => {
    const { options: opts } = options();
    const { event, prevented } = pasteEvent({ text: LONG });
    handlerFor(opts)(event);
    expect(prevented()).toBe(true);
    const { request } = prompt();
    expect(request.title).toBe("Send this as a file?");
    expect(request.confirmLabel).toBe("Send as message.txt");
    expect(request.cancelLabel).toBe("Keep as text");
    expect(request.description).toContain("2,500 characters");
  });

  it("speaks Turkish", () => {
    const { options: opts } = options();
    handlerFor(opts, "tr")(pasteEvent({ text: LONG }).event);
    const { request } = prompt();
    expect(request.title).toBe("Dosya olarak gönderilsin mi?");
    expect(request.confirmLabel).toBe("Dosya olarak gönder");
    expect(request.cancelLabel).toBe("Mesajda kalsın");
  });
});

describe("Send as message.txt", () => {
  it.each(["prompt", "staging"])("leaves a coincidental substring typed during the %s alone", async when => {
    const { options: opts, addFiles, setValue } = options({ value: "a" });
    handlerFor(opts)(pasteEvent({ text: LONG, start: 1 }).event);
    if (when === "prompt") opts.value = "cat";
    else addFiles.mockImplementation(async () => {
      opts.value = "cat";
      return { kind: "added" };
    });
    confirmQueue.settle(prompt().id, { status: "confirmed" });
    await settled();
    expect(await addFiles.mock.calls[0]![0][0]!.content.text()).toBe(when === "prompt" ? LONG : `a${LONG}`);
    expect(setValue).not.toHaveBeenCalled();
  });

  it("never adds a refused earlier submission restored while the prompt was open", async () => {
    const { options: opts, addFiles, setValue } = options({ value: "abc" });
    handlerFor(opts)(pasteEvent({ text: LONG, start: 1, end: 2 }).event);
    opts.value = "#staff \nabc";
    confirmQueue.settle(prompt().id, { status: "confirmed" });
    await settled();
    expect(await addFiles.mock.calls[0]![0][0]!.content.text()).toBe(`a${LONG}c`);
    expect(setValue).toHaveBeenCalledWith("#staff \n");
  });

  it("leaves an edited draft intact and stages only the paste if the original text changed", async () => {
    const { options: opts, addFiles, setValue } = options({ value: "abc" });
    handlerFor(opts)(pasteEvent({ text: LONG, start: 3 }).event);
    opts.value = "a new bc";
    confirmQueue.settle(prompt().id, { status: "confirmed" });
    await settled();
    expect(await addFiles.mock.calls[0]![0][0]!.content.text()).toBe(LONG);
    expect(setValue).not.toHaveBeenCalled();
  });

  it("rechecks the draft after asynchronous file redaction", async () => {
    const { options: opts, addFiles, setValue } = options({ value: "abc" });
    opts.fileText = async text => {
      opts.value = "a new bc";
      return text.replace("#staff", "#…");
    };
    handlerFor(opts)(pasteEvent({ text: `#staff${LONG}`, start: 3 }).event);
    confirmQueue.settle(prompt().id, { status: "confirmed" });
    await settled();
    expect((await addFiles.mock.calls[0]![0][0]!.content.text()).slice(0, 3)).toBe("#…x");
    expect(setValue).not.toHaveBeenCalled();
  });
  it("stages the whole draft as that file, and clears the field once the tray has it", async () => {
    const { options: opts, addFiles, setValue } = options({ value: "before " });
    handlerFor(opts)(pasteEvent({ text: LONG, start: 7 }).event);
    confirmQueue.settle(prompt().id, { status: "confirmed" });
    await settled();
    expect(addFiles).toHaveBeenCalledTimes(1);
    const [[file]] = addFiles.mock.calls[0];
    expect(file.name).toBe("message.txt");
    expect(file.type).toBe("text/plain");
    expect(file.size).toBe(`before ${LONG}`.length);
    expect(await file.content.text()).toBe(`before ${LONG}`);
    expect(setValue).toHaveBeenCalledWith("");
  });

  it("keeps the draft when the tray did not take the file (busy, failed, refused)", async () => {
    for (const outcome of [
      { kind: "busy" },
      { kind: "failed" },
      { kind: "refused", code: "space_attachment_selection_full" },
    ] as const) {
      const { options: opts, addFiles, setValue } = options({ value: "before " });
      addFiles.mockResolvedValue(outcome);
      handlerFor(opts)(pasteEvent({ text: LONG, start: 7 }).event);
      confirmQueue.settle(prompt().id, { status: "confirmed" });
      await settled();
      expect(addFiles, outcome.kind).toHaveBeenCalledTimes(1);
      expect(setValue, outcome.kind).not.toHaveBeenCalled();
    }
  });

  it.each([
    ["before and then some more", "and then some more"],
    ["before and before again", "and before again"],
    ["before \nbefore ", "before \n"],
  ])("removes just the staged draft when the field becomes %j", async (current, remaining) => {
    const { options: opts, addFiles, setValue } = options({ value: "before " });
    addFiles.mockImplementation(() => {
      opts.value = current;
      return Promise.resolve({ kind: "added" });
    });
    handlerFor(opts)(pasteEvent({ text: LONG, start: 7 }).event);
    confirmQueue.settle(prompt().id, { status: "confirmed" });
    await settled();
    expect(addFiles).toHaveBeenCalledTimes(1);
    expect(await addFiles.mock.calls[0]![0][0]!.content.text()).toBe(`before ${LONG}`);
    expect(setValue).toHaveBeenCalledWith(remaining);
  });
});

describe("Keep as text", () => {
  it("pastes the text where the caret was, as the field would have", async () => {
    const { options: opts, addFiles, edit } = options({ value: "before after" });
    handlerFor(opts)(pasteEvent({ text: LONG, start: 6 }).event);
    confirmQueue.settle(prompt().id, { status: "cancelled" });
    await settled();
    expect(addFiles).not.toHaveBeenCalled();
    expect(edit).toHaveBeenCalledWith(`before${LONG} after`, 6 + LONG.length);
  });

  it("replaces the selection, and is what Esc on the prompt does too (nothing is lost)", async () => {
    const { options: opts, edit } = options({ value: "0123456789" });
    handlerFor(opts)(pasteEvent({ text: LONG, start: 2, end: 8 }).event);
    // The prompt's Esc and its cancel button both answer "cancelled".
    confirmQueue.settle(prompt().id, { status: "cancelled" });
    await settled();
    expect(edit).toHaveBeenCalledWith(`01${LONG}89`, 2 + LONG.length);
  });

  it("writes the text into the draft as it stands when the prompt is answered", async () => {
    const { options: opts, edit } = options({ value: "" });
    handlerFor(opts)(pasteEvent({ text: LONG, start: 0 }).event);
    // The reader typed while the prompt was open.
    opts.value = "typed ";
    confirmQueue.settle(prompt().id, { status: "cancelled" });
    await settled();
    expect(edit).toHaveBeenCalledWith(`${LONG}typed `, LONG.length);
  });
});

describe("a text over the limit", () => {
  const OVER = "y".repeat(4_200);

  it("says the limit and offers the file as the only way", () => {
    const { options: opts } = options();
    handlerFor(opts)(pasteEvent({ text: OVER }).event);
    const { request } = prompt();
    expect(request.description).toContain("4,200 characters");
    expect(request.description).toContain("4,000 characters");
    expect(request.cancelLabel).toBe("Don't paste");
  });

  it("pastes nothing when the reader declines", async () => {
    const { options: opts, addFiles, edit, setValue } = options({ value: "kept" });
    handlerFor(opts)(pasteEvent({ text: OVER, start: 4 }).event);
    confirmQueue.settle(prompt().id, { status: "cancelled" });
    await settled();
    expect(addFiles).not.toHaveBeenCalled();
    expect(edit).not.toHaveBeenCalled();
    expect(setValue).not.toHaveBeenCalled();
  });

  it("counts bytes where the limit is in bytes (a direct message)", () => {
    // 6,000 two-byte letters are 12,000 bytes: under 16,384, so the text may stay text.
    const { options: opts } = options({
      maxLength: 16_384,
      counter: { bytes: true },
      limitLabel: "16,384 bytes",
    });
    handlerFor(opts)(pasteEvent({ text: "ç".repeat(6_000) }).event);
    expect(prompt().request.cancelLabel).toBe("Keep as text");
    confirmQueue.drain();
    // 9,000 of them are 18,000 bytes: over.
    handlerFor(opts)(pasteEvent({ text: "ç".repeat(9_000) }).event);
    expect(prompt().request.cancelLabel).toBe("Don't paste");
  });
});

describe("a prompt the composer's going away invalidated", () => {
  it("never stages the old conversation's file or clears the new conversation", async () => {
    const { options: opts, addFiles, setValue } = options({ value: "same", contextKey: "first" });
    handlerFor(opts)(pasteEvent({ text: LONG }).event);
    const id = prompt().id;
    opts.contextKey = "second";
    confirmQueue.settle(id, { status: "confirmed" });
    await settled();
    expect(addFiles).not.toHaveBeenCalled();
    expect(setValue).not.toHaveBeenCalled();
  });
  it("does nothing", async () => {
    const { options: opts, addFiles, edit, setValue } = options();
    handlerFor(opts)(pasteEvent({ text: LONG }).event);
    confirmQueue.settle(prompt().id, { status: "invalidated" });
    await settled();
    expect(addFiles).not.toHaveBeenCalled();
    expect(edit).not.toHaveBeenCalled();
    expect(setValue).not.toHaveBeenCalled();
  });
});

describe("the start of the text the prompt shows", () => {
  it("is the whole of a short text", () => {
    expect(longTextPreview("short")).toBe("short");
    expect(longTextPreview("a".repeat(400))).toBe("a".repeat(400));
  });

  it("is the first 400 characters and an ellipsis for a long one", () => {
    expect(longTextPreview("b".repeat(401))).toBe(`${"b".repeat(400)}…`);
  });

  it("never ends on half of a surrogate pair", () => {
    // The 400th unit is the first half of a pair: it is dropped, not shown as a broken character.
    const text = `${"c".repeat(399)}\u{1F525}${"d".repeat(10)}`;
    expect(longTextPreview(text)).toBe(`${"c".repeat(399)}…`);
  });
});
