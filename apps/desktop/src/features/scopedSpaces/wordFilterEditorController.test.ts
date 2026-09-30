import { describe, expect, it, vi } from "vitest";

import type { ScopedWordFilter } from "../../bridge/scopedWordFilterBridge";
import { enCatalog } from "../../i18n/catalogs/en";
import type { ConfirmRequest, ConfirmResult } from "../../shared/ui/overlay/confirmQueue";
import {
  createWordFilterEditor,
  type WordFilterEditor,
  type WordFilterEditorDeps,
} from "./wordFilterEditorController";
import { editorDirty } from "./wordFilterEditorModel";

const FILTER: ScopedWordFilter = {
  entries: [
    { text: "spam", matchMode: "word", action: "block" },
    { text: "salak", matchMode: "prefix", action: "hold" },
  ],
  presets: [{ list: "english", action: "mask" }],
  holdDays: 7,
  canModerate: true,
};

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

function setup(
  overrides: Partial<WordFilterEditorDeps> = {},
  answer: ConfirmResult<unknown>["status"] = "confirmed",
) {
  const questions: ConfirmRequest<unknown>[] = [];
  const deps: WordFilterEditorDeps = {
    load: vi.fn(async () => FILTER),
    save: vi.fn(async () => ({ ok: true as const, changed: true })),
    confirm: (async (request: ConfirmRequest<unknown>): Promise<ConfirmResult<unknown>> => {
      questions.push(request);
      return { status: answer };
    }) as WordFilterEditorDeps["confirm"],
    text: () => enCatalog.wordFilter.section,
    ...overrides,
  };
  return { editor: createWordFilterEditor(deps), deps, questions };
}

async function ready(editor: WordFilterEditor) {
  await editor.start();
}

function add(editor: WordFilterEditor, text: string) {
  editor.dispatch({ type: "input", text });
  editor.dispatch({ type: "add" });
}

describe("reading the filter", () => {
  it("shows the filter once read, and the draft is the Space's rule", async () => {
    const { editor } = setup();
    expect(editor.getState().phase).toBe("loading");
    await ready(editor);
    expect(editor.getState().phase).toBe("ready");
    expect(editor.getState().draft?.entries).toHaveLength(2);
  });

  it("is an error when the first read fails, and reads again on the retry", async () => {
    const load = vi.fn().mockRejectedValueOnce({ code: "scoped_storage_unavailable" }).mockResolvedValue(FILTER);
    const { editor } = setup({ load });
    await ready(editor);
    expect(editor.getState()).toMatchObject({ phase: "error", errorCode: "scoped_storage_unavailable" });
    await editor.restart();
    expect(editor.getState().phase).toBe("ready");
  });

  it("never shows a failure of a re-read behind the editor", async () => {
    const load = vi.fn().mockResolvedValueOnce(FILTER).mockRejectedValue({ code: "scoped_internal" });
    const { editor } = setup({ load });
    await ready(editor);
    await editor.read(true);
    expect(editor.getState().phase).toBe("ready");
    expect(editor.getState().errorCode).toBeNull();
  });

  it("reads once more when a read is asked for while one is out", async () => {
    const first = deferred<ScopedWordFilter>();
    const load = vi.fn().mockReturnValueOnce(first.promise).mockResolvedValue({ ...FILTER, holdDays: 30 });
    const { editor } = setup({ load });
    const started = editor.start();
    editor.changed();
    editor.changed();
    first.resolve(FILTER);
    await started;
    await vi.waitFor(() => expect(load).toHaveBeenCalledTimes(2));
    await vi.waitFor(() => expect(editor.getState().saved?.holdDays).toBe(30));
  });

  it("drops an answer that lands after the editor was stopped (another Space)", async () => {
    const late = deferred<ScopedWordFilter>();
    const { editor } = setup({ load: vi.fn(() => late.promise) });
    const started = editor.start();
    editor.stop();
    late.resolve(FILTER);
    await started;
    expect(editor.getState().phase).toBe("loading");
  });
});

describe("saving", () => {
  it("saves the draft, says so, and reads the Space's own answer", async () => {
    const { editor, deps, questions } = setup();
    await ready(editor);
    add(editor, "casino");
    await editor.save();
    expect(deps.save).toHaveBeenCalledWith(expect.objectContaining({ holdDays: 7 }));
    const sent = vi.mocked(deps.save).mock.calls[0]?.[0];
    expect(sent?.entries.map((entry) => entry.text)).toEqual(["spam", "salak", "casino"]);
    expect(editor.getState().outcome).toEqual({ kind: "saved" });
    // Only additions: nothing stops being filtered, so nothing is asked.
    expect(questions).toHaveLength(0);
    await vi.waitFor(() => expect(deps.load).toHaveBeenCalledTimes(2));
  });

  it("asks first when the save stops filtering words, naming how many", async () => {
    const { editor, deps, questions } = setup();
    await ready(editor);
    editor.dispatch({ type: "remove", index: 0 });
    editor.dispatch({ type: "preset", list: "english", action: null });
    await editor.save();
    expect(questions).toHaveLength(1);
    expect(questions[0]).toMatchObject({
      title: "Save the word filter?",
      confirmLabel: "Save",
      tone: "danger",
      description: "1 word and 1 built-in list will stop being filtered for everyone in this Space.",
    });
    expect(deps.save).toHaveBeenCalledTimes(1);
  });

  it("saves nothing when the question is declined, and keeps the draft", async () => {
    const { editor, deps } = setup({}, "cancelled");
    await ready(editor);
    editor.dispatch({ type: "remove", index: 0 });
    await editor.save();
    expect(deps.save).not.toHaveBeenCalled();
    expect(editorDirty(editor.getState())).toBe(true);
    expect(editor.getState().saving).toBe(false);
  });

  it("saves nothing when another moderator changed the rule while the question was open", async () => {
    const load = vi.fn().mockResolvedValueOnce(FILTER).mockResolvedValue({ ...FILTER, holdDays: 21 });
    const gate = deferred<void>();
    const answered: string[] = [];
    const confirm = (async (request: ConfirmRequest<unknown>): Promise<ConfirmResult<unknown>> => {
      await gate.promise;
      const status = request.target?.isCurrent() === false ? "invalidated" : "confirmed";
      answered.push(status);
      return { status } as ConfirmResult<unknown>;
    }) as WordFilterEditorDeps["confirm"];
    const { editor, deps } = setup({ load, confirm });
    await ready(editor);
    editor.dispatch({ type: "remove", index: 0 });

    const saving = editor.save();
    editor.changed();
    await vi.waitFor(() => expect(editor.getState().changedElsewhere).toBe(true));
    gate.resolve();
    await saving;

    expect(answered).toEqual(["invalidated"]);
    expect(deps.save).not.toHaveBeenCalled();
    // The draft is kept for the person to look at, beside the note that the rule changed.
    expect(editor.getState().draft?.entries).toHaveLength(1);
    expect(editor.getState().saving).toBe(false);
  });

  it("asks before saving over what another moderator saved, and saves once it is accepted", async () => {
    const load = vi.fn().mockResolvedValueOnce(FILTER).mockResolvedValue({ ...FILTER, holdDays: 21 });
    const { editor, deps, questions } = setup({ load });
    await ready(editor);
    add(editor, "casino");
    editor.changed();
    await vi.waitFor(() => expect(editor.getState().changedElsewhere).toBe(true));

    await editor.save();

    expect(questions).toHaveLength(1);
    expect(questions[0]).toMatchObject({
      title: "Save the word filter?",
      tone: "danger",
      description:
        "Another moderator changed the word filter while you were editing. Saving replaces their changes with yours.",
    });
    expect(deps.save).toHaveBeenCalledTimes(1);
  });

  it("saves nothing when the question about another moderator's change is declined", async () => {
    const load = vi.fn().mockResolvedValueOnce(FILTER).mockResolvedValue({ ...FILTER, holdDays: 21 });
    const { editor, deps } = setup({ load }, "cancelled");
    await ready(editor);
    add(editor, "casino");
    editor.changed();
    await vi.waitFor(() => expect(editor.getState().changedElsewhere).toBe(true));

    await editor.save();

    expect(deps.save).not.toHaveBeenCalled();
    expect(editorDirty(editor.getState())).toBe(true);
  });

  it("asks once, with both sentences, when the save also stops filtering words", async () => {
    const load = vi.fn().mockResolvedValueOnce(FILTER).mockResolvedValue({ ...FILTER, holdDays: 21 });
    const { editor, questions } = setup({ load });
    await ready(editor);
    editor.dispatch({ type: "remove", index: 0 });
    editor.changed();
    await vi.waitFor(() => expect(editor.getState().changedElsewhere).toBe(true));

    await editor.save();

    expect(questions).toHaveLength(1);
    expect(questions[0]?.description).toBe(
      "Another moderator changed the word filter while you were editing. Saving replaces their changes with yours. 1 word will stop being filtered for everyone in this Space.",
    );
  });

  it("keeps the question valid when a re-read finds the very rule that was described", async () => {
    const load = vi.fn().mockResolvedValue(FILTER);
    const gate = deferred<void>();
    const answered: string[] = [];
    const confirm = (async (request: ConfirmRequest<unknown>): Promise<ConfirmResult<unknown>> => {
      await gate.promise;
      const status = request.target?.isCurrent() === false ? "invalidated" : "confirmed";
      answered.push(status);
      return { status } as ConfirmResult<unknown>;
    }) as WordFilterEditorDeps["confirm"];
    const { editor, deps } = setup({ load, confirm });
    await ready(editor);
    editor.dispatch({ type: "remove", index: 0 });

    const saving = editor.save();
    // A change event whose answer is the rule already held: nothing changed under the question.
    await editor.read(true);
    gate.resolve();
    await saving;

    expect(answered).toEqual(["confirmed"]);
    expect(deps.save).toHaveBeenCalledTimes(1);
  });

  it("keeps the draft and names the code when the backend refuses", async () => {
    const save = vi.fn(async () => ({ ok: false as const, errorCode: "scoped_rejected" }));
    const { editor } = setup({ save });
    await ready(editor);
    add(editor, "casino");
    await editor.save();
    expect(editor.getState().outcome).toEqual({ kind: "failed", errorCode: "scoped_rejected" });
    expect(editorDirty(editor.getState())).toBe(true);
    // The refusal is not followed by a re-read that would replace the draft.
    expect(editor.getState().draft?.entries).toHaveLength(3);
  });

  it("says nothing changed when the backend wrote nothing", async () => {
    const save = vi.fn(async () => ({ ok: true as const, changed: false }));
    const { editor } = setup({ save });
    await ready(editor);
    editor.dispatch({ type: "holdDays", days: 9 });
    await editor.save();
    expect(editor.getState().outcome).toEqual({ kind: "unchanged" });
  });

  it("takes one save at a time: a second click while one is out is ignored", async () => {
    const answer = deferred<{ ok: true; changed: boolean }>();
    const save = vi.fn(() => answer.promise);
    const { editor } = setup({ save });
    await ready(editor);
    add(editor, "casino");
    const first = editor.save();
    await editor.save();
    expect(save).toHaveBeenCalledTimes(1);
    answer.resolve({ ok: true, changed: true });
    await first;
  });

  it("has nothing to save when nothing changed", async () => {
    const { editor, deps } = setup();
    await ready(editor);
    await editor.save();
    expect(deps.save).not.toHaveBeenCalled();
  });

  it("drops the answer of a save that lands after the editor was stopped", async () => {
    const answer = deferred<{ ok: true; changed: boolean }>();
    const { editor, deps } = setup({ save: vi.fn(() => answer.promise) });
    await ready(editor);
    add(editor, "casino");
    const saving = editor.save();
    editor.stop();
    answer.resolve({ ok: true, changed: true });
    await saving;
    expect(editor.getState().outcome).toBeNull();
    // No re-read for a Space the editor left.
    expect(deps.load).toHaveBeenCalledTimes(1);
  });
});

describe("the Space changing while the moderator edits", () => {
  it("takes the new rule when the draft has no changes", async () => {
    const load = vi.fn().mockResolvedValueOnce(FILTER).mockResolvedValue({ ...FILTER, holdDays: 21 });
    const { editor } = setup({ load });
    await ready(editor);
    editor.changed();
    await vi.waitFor(() => expect(editor.getState().draft?.holdDays).toBe(21));
    expect(editor.getState().changedElsewhere).toBe(false);
  });

  it("keeps a draft with changes and says another moderator saved; a reload takes the Space's rule", async () => {
    const load = vi.fn().mockResolvedValueOnce(FILTER).mockResolvedValue({ ...FILTER, holdDays: 21 });
    const { editor } = setup({ load });
    await ready(editor);
    add(editor, "casino");
    editor.changed();
    await vi.waitFor(() => expect(editor.getState().changedElsewhere).toBe(true));
    expect(editor.getState().draft?.entries).toHaveLength(3);
    await editor.read(false);
    expect(editor.getState().changedElsewhere).toBe(false);
    expect(editor.getState().draft).toMatchObject({ holdDays: 21 });
    expect(editor.getState().draft?.entries).toHaveLength(2);
  });

  it("ignores a change event while a save of ours is out", async () => {
    const answer = deferred<{ ok: true; changed: boolean }>();
    const { editor, deps } = setup({ save: vi.fn(() => answer.promise) });
    await ready(editor);
    add(editor, "casino");
    const saving = editor.save();
    editor.changed();
    expect(deps.load).toHaveBeenCalledTimes(1);
    answer.resolve({ ok: true, changed: true });
    await saving;
    await vi.waitFor(() => expect(deps.load).toHaveBeenCalledTimes(2));
  });
});
