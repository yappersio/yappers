import { describe, expect, it } from "vitest";

import type { ScopedWordFilter } from "../../bridge/scopedWordFilterBridge";
import {
  editorCanSave,
  editorDirty,
  editorReducer,
  INITIAL_EDITOR,
  ruleOf,
  type EditorAction,
  type EditorState,
} from "./wordFilterEditorModel";

const FILTER: ScopedWordFilter = {
  entries: [
    { text: "spam", matchMode: "word", action: "block" },
    { text: "salak", matchMode: "prefix", action: "hold" },
  ],
  presets: [{ list: "english", action: "mask" }],
  holdDays: 7,
  canModerate: true,
};

function run(actions: EditorAction[], from: EditorState = INITIAL_EDITOR): EditorState {
  return actions.reduce(editorReducer, from);
}

const READY = run([{ type: "loaded", filter: FILTER }]);

describe("reading the filter", () => {
  it("starts reading, shows the filter once read, and turns its rule into the draft", () => {
    expect(INITIAL_EDITOR.phase).toBe("loading");
    expect(READY.phase).toBe("ready");
    expect(READY.saved).toBe(FILTER);
    expect(READY.draft).toEqual(ruleOf(FILTER));
    expect(editorDirty(READY)).toBe(false);
    expect(editorCanSave(READY)).toBe(false);
  });

  it("is an error only when the first read fails; a filter already on screen stays", () => {
    expect(run([{ type: "failed", errorCode: "scoped_internal" }])).toMatchObject({
      phase: "error",
      errorCode: "scoped_internal",
    });
    expect(editorReducer(READY, { type: "failed", errorCode: "scoped_internal" })).toBe(READY);
  });

  it("goes back to reading on a reset", () => {
    expect(editorReducer(READY, { type: "reset" })).toEqual(INITIAL_EDITOR);
  });
});

describe("adding words", () => {
  it("adds the words typed with the chosen action and empties the field", () => {
    const state = run([
      { type: "chooseAction", action: "mask" },
      { type: "input", text: "casino, buy now" },
      { type: "add" },
    ], READY);
    expect(state.draft?.entries.slice(2)).toEqual([
      { text: "casino", matchMode: "word", action: "mask" },
      { text: "buy now", matchMode: "word", action: "mask" },
    ]);
    expect(state.input).toBe("");
    expect(state.failures).toEqual([]);
    expect(state.lastAdded).toBe(2);
    expect(editorDirty(state)).toBe(true);
    expect(editorCanSave(state)).toBe(true);
  });

  it("keeps in the field only what could not be added, with why", () => {
    const state = run([{ type: "input", text: "fresh, sp*am, spam" }, { type: "add" }], READY);
    expect(state.draft?.entries.map((entry) => entry.text)).toEqual(["spam", "salak", "fresh"]);
    expect(state.input).toBe("sp*am, spam");
    expect(state.failures).toEqual([
      { label: "sp*am", problem: "star" },
      { label: "spam", problem: "duplicate" },
    ]);
    expect(state.lastAdded).toBe(1);
  });

  it("says an empty field cannot be added, and changes nothing", () => {
    const state = run([{ type: "input", text: " , " }, { type: "add" }], READY);
    expect(state.failures).toEqual([{ label: "", problem: "empty" }]);
    expect(state.draft).toEqual(READY.draft);
  });

  it("forgets the last add's lines when the person types again", () => {
    const failed = run([{ type: "input", text: "!!!" }, { type: "add" }], READY);
    expect(failed.failures).toHaveLength(1);
    expect(editorReducer(failed, { type: "input", text: "!!" })).toMatchObject({ failures: [], lastAdded: 0 });
  });
});

describe("the other edits", () => {
  it("removes a word, sets a list's action and turns it off", () => {
    const removed = editorReducer(READY, { type: "remove", index: 0 });
    expect(removed.draft?.entries.map((entry) => entry.text)).toEqual(["salak"]);
    const turkish = editorReducer(READY, { type: "preset", list: "turkish", action: "hold" });
    expect(turkish.draft?.presets).toEqual([
      { list: "english", action: "mask" },
      { list: "turkish", action: "hold" },
    ]);
    expect(editorReducer(READY, { type: "preset", list: "english", action: null }).draft?.presets).toEqual([]);
  });

  it("keeps the hold days within 1 to 90", () => {
    expect(editorReducer(READY, { type: "holdDays", days: 30 }).draft?.holdDays).toBe(30);
    expect(editorReducer(READY, { type: "holdDays", days: 0 }).draft?.holdDays).toBe(1);
    expect(editorReducer(READY, { type: "holdDays", days: 400 }).draft?.holdDays).toBe(90);
    expect(editorReducer(READY, { type: "holdDays", days: 3.6 }).draft?.holdDays).toBe(4);
  });

  it("ignores a number of days that is not a number", () => {
    expect(editorReducer(READY, { type: "holdDays", days: Number.NaN })).toBe(READY);
    expect(editorReducer(READY, { type: "holdDays", days: Number.POSITIVE_INFINITY })).toBe(READY);
  });

  it("is clean again when an edit is undone by hand", () => {
    const edited = run([{ type: "input", text: "casino" }, { type: "add" }], READY);
    expect(editorDirty(edited)).toBe(true);
    expect(editorDirty(editorReducer(edited, { type: "remove", index: 2 }))).toBe(false);
  });

  it("undoes every edit on revert, and clears the field", () => {
    const edited = run(
      [{ type: "input", text: "casino, !!!" }, { type: "add" }, { type: "holdDays", days: 30 }],
      READY,
    );
    const reverted = editorReducer(edited, { type: "revert" });
    expect(reverted.draft).toEqual(ruleOf(FILTER));
    expect(reverted).toMatchObject({ input: "", failures: [], lastAdded: 0, outcome: null });
    expect(editorDirty(reverted)).toBe(false);
  });
});

describe("saving", () => {
  const edited = run([{ type: "input", text: "casino" }, { type: "add" }], READY);

  it("marks the save under way, and takes no second save while it is", () => {
    const saving = editorReducer(edited, { type: "saving" });
    expect(saving.saving).toBe(true);
    expect(editorCanSave(saving)).toBe(false);
  });

  it("counts what was saved as the Space's rule at once, so the draft is clean", () => {
    const saved = editorReducer(editorReducer(edited, { type: "saving" }), { type: "saved", changed: true });
    expect(saved.saving).toBe(false);
    expect(saved.outcome).toEqual({ kind: "saved" });
    expect(editorDirty(saved)).toBe(false);
    expect(saved.saved?.entries.map((entry) => entry.text)).toEqual(["spam", "salak", "casino"]);
    // The permission it was read with is kept.
    expect(saved.saved?.canModerate).toBe(true);
  });

  it("says nothing changed when the backend wrote nothing", () => {
    const saved = editorReducer(editorReducer(edited, { type: "saving" }), { type: "saved", changed: false });
    expect(saved.outcome).toEqual({ kind: "unchanged" });
  });

  it("keeps the draft and names the code when the save fails", () => {
    const failed = editorReducer(editorReducer(edited, { type: "saving" }), {
      type: "saveFailed",
      errorCode: "scoped_rejected",
    });
    expect(failed.saving).toBe(false);
    expect(failed.outcome).toEqual({ kind: "failed", errorCode: "scoped_rejected" });
    expect(editorDirty(failed)).toBe(true);
    expect(editorCanSave(failed)).toBe(true);
  });

  it("forgets the outcome at the next edit", () => {
    const saved = editorReducer(editorReducer(edited, { type: "saving" }), { type: "saved", changed: true });
    expect(editorReducer(saved, { type: "holdDays", days: 9 }).outcome).toBeNull();
  });
});

describe("a change made elsewhere", () => {
  const elsewhere: ScopedWordFilter = {
    ...FILTER,
    entries: [...FILTER.entries, { text: "promo", matchMode: "word", action: "hold" }],
  };

  it("replaces a clean draft at once", () => {
    const state = editorReducer(READY, { type: "refreshed", filter: elsewhere });
    expect(state.draft?.entries.map((entry) => entry.text)).toEqual(["spam", "salak", "promo"]);
    expect(state.changedElsewhere).toBe(false);
  });

  it("keeps a draft with changes, and says another moderator saved meanwhile", () => {
    const mine = run([{ type: "input", text: "casino" }, { type: "add" }], READY);
    const state = editorReducer(mine, { type: "refreshed", filter: elsewhere });
    expect(state.changedElsewhere).toBe(true);
    expect(state.draft?.entries.map((entry) => entry.text)).toEqual(["spam", "salak", "casino"]);
    expect(state.saved).toBe(elsewhere);
  });

  it("does nothing when the rule read is the rule held", () => {
    const mine = run([{ type: "input", text: "casino" }, { type: "add" }], READY);
    const state = editorReducer(mine, { type: "refreshed", filter: { ...FILTER } });
    expect(state.changedElsewhere).toBe(false);
    expect(state.draft).toBe(mine.draft);
  });

  it("is not a change made elsewhere when the event lands right after our own save", () => {
    const mine = run(
      [{ type: "input", text: "casino" }, { type: "add" }, { type: "saving" }, { type: "saved", changed: true }],
      READY,
    );
    const ours: ScopedWordFilter = {
      ...FILTER,
      entries: [...FILTER.entries, { text: "casino", matchMode: "word", action: "hold" }],
    };
    const state = editorReducer(mine, { type: "refreshed", filter: ours });
    expect(state.changedElsewhere).toBe(false);
    expect(editorDirty(state)).toBe(false);
  });

  it("is dropped for a reload: the draft becomes what the Space has", () => {
    const mine = run([{ type: "input", text: "casino" }, { type: "add" }], READY);
    const flagged = editorReducer(mine, { type: "refreshed", filter: elsewhere });
    const reloaded = editorReducer(flagged, { type: "loaded", filter: elsewhere });
    expect(reloaded.changedElsewhere).toBe(false);
    expect(reloaded.draft?.entries.map((entry) => entry.text)).toEqual(["spam", "salak", "promo"]);
  });
});
