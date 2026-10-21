import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedWordFilter } from "../../bridge/scopedWordFilterBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole } from "../../test/markup";
import {
  ScopedWordFilterEditorView,
  type WordFilterEditorViewProps,
} from "./ScopedWordFilterEditor";
import {
  editorReducer,
  INITIAL_EDITOR,
  type EditorAction,
  type EditorState,
} from "./wordFilterEditorModel";

type Locale = "en" | "tr";

const FILTER: ScopedWordFilter = {
  entries: [
    { text: "spam", matchMode: "word", action: "block" },
    { text: "salak", matchMode: "prefix", action: "hold" },
    { text: "casino", matchMode: "word", action: "hold" },
    { text: "follow4follow", matchMode: "word", action: "mask" },
  ],
  presets: [{ list: "english", action: "mask" }],
  holdDays: 7,
  canModerate: true,
};

function stateOf(actions: EditorAction[], filter: ScopedWordFilter = FILTER): EditorState {
  return actions.reduce(editorReducer, editorReducer(INITIAL_EDITOR, { type: "loaded", filter }));
}

function render(state: EditorState, locale: Locale = "en"): string {
  const props: WordFilterEditorViewProps = {
    state,
    onInput: () => undefined,
    onAction: () => undefined,
    onAdd: () => undefined,
    onRemove: () => undefined,
    onPreset: () => undefined,
    onHoldDays: () => undefined,
    onSave: () => undefined,
    onRevert: () => undefined,
    onReload: () => undefined,
    onRetry: () => undefined,
  };
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedWordFilterEditorView {...props} />
    </I18nProvider>,
  );
}

describe("the word filter editor, before and beside the filter", () => {
  it("shows skeletons while the filter is read, named for assistive technology", () => {
    const html = render(INITIAL_EDITOR);
    expect(byRole(html, "status", "Loading the word filter")).not.toBeNull();
    expect(byRole(html, "button", "Save word filter")).toBeNull();
  });

  it("says the read failed in words, with a retry", () => {
    const html = render(editorReducer(INITIAL_EDITOR, { type: "failed", errorCode: "scoped_storage_unavailable" }));
    expect(html).toContain("Yappers could not read the word filter");
    expect(html).toContain("Local storage is unavailable");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
  });

  it("offers nothing to change without the permission, and says which one it needs", () => {
    const html = render(stateOf([], { ...FILTER, canModerate: false }));
    expect(html).toContain("Changing the word filter needs the Moderate messages permission.");
    expect(byRole(html, "button", "Add")).toBeNull();
    expect(byRole(html, "button", "Save word filter")).toBeNull();
  });
});

describe("the word filter editor with a filter", () => {
  it("groups the words by what happens on a match, each as a chip that can be removed", () => {
    const html = render(stateOf([]));
    expect(html).toContain("Masked (1)");
    expect(html).toContain("Held for review (2)");
    expect(html).toContain("Blocked (1)");
    for (const label of ["spam", "salak*", "casino", "follow4follow"]) {
      expect(byRole(html, "button", `Remove ${label}`)).not.toBeNull();
    }
    // A prefix entry says what it matches to assistive technology.
    expect(html).toContain('aria-label="salak*, every word that starts with it"');
    expect(html).toContain('data-match="prefix"');
    expect(html).toContain('data-action="block"');
  });

  it("leaves out a group with no words, and says when there are none at all", () => {
    const removeFirst: EditorAction = { type: "remove", index: 0 };
    const onlyMask = render(stateOf([removeFirst, removeFirst, removeFirst]));
    expect(onlyMask).toContain("Masked (1)");
    expect(onlyMask).not.toContain("Blocked");
    expect(onlyMask).not.toContain("Held for review (");
    const none = render(stateOf([removeFirst, removeFirst, removeFirst, removeFirst]));
    expect(none).toContain("No words yet. Add some above, or switch on a built-in list.");
  });

  it("states the limits before anything is saved, and how many words are used", () => {
    expect(render(stateOf([]))).toContain("4 of 1,000 words. Each word is at most 64 bytes.");
    const more = render(stateOf([{ type: "input", text: "one, two" }, { type: "add" }]));
    expect(more).toContain("6 of 1,000 words.");
  });

  it("counts the bytes of the word being typed against the limit", () => {
    const html = render(stateOf([{ type: "input", text: "salak\u0131*" }]));
    expect(html).toContain("7 / 64");
    expect(render(stateOf([]))).not.toContain(" / 64");
  });

  it("explains how to add words and what the chosen action does", () => {
    const html = render(stateOf([]));
    expect(html).toContain("Separate words with commas.");
    expect(html).toContain("spam* catches spammer");
    expect(html).toContain("Hides the message from everyone but its author and moderators until one approves it.");
    const mask = render(stateOf([{ type: "chooseAction", action: "mask" }]));
    expect(mask).toContain("Shows *** instead of the word, in every message.");
    const block = render(stateOf([{ type: "chooseAction", action: "block" }]));
    expect(block).toContain("the sender&#x27;s Yappers refuses to send it, naming the word.");
    // The three actions are one choice.
    expect(byRole(html, "radio", "Mask")).not.toBeNull();
    expect(byRole(html, "radio", "Hold for review")).not.toBeNull();
    expect(byRole(html, "radio", "Block")).not.toBeNull();
  });

  it("names what a typed word could not be added for, in its own line", () => {
    const html = render(stateOf([{ type: "input", text: "sp*am" }, { type: "add" }]));
    expect(html).toContain("Only a final * is allowed, as in spam*.");
    const duplicate = render(stateOf([{ type: "input", text: "SPAM" }, { type: "add" }]));
    expect(duplicate).toContain("&quot;SPAM&quot; is already in the list.");
    const tooLong = render(stateOf([{ type: "input", text: "a".repeat(65) }, { type: "add" }]));
    expect(tooLong).toContain("Too long: a word is at most 64 bytes.");
    const empty = render(stateOf([{ type: "add" }]));
    expect(empty).toContain("Type a word first.");
  });

  it("keeps the rejected-word reason inline and shows no inline added line (the count is a toast)", () => {
    const html = render(stateOf([{ type: "input", text: "one, two, !!!" }, { type: "add" }]));
    expect(html).not.toContain("Added 2 words.");
    expect(html).not.toContain('data-part="added"');
    expect(html).toContain("A word needs at least a letter or a digit.");
    expect(render(stateOf([{ type: "input", text: "one" }, { type: "add" }]))).not.toContain("Added 1 word.");
  });

  it("shows each built-in list with its action, or off, and the days a held message waits", () => {
    const html = render(stateOf([]));
    expect(html).toContain("English list");
    expect(html).toContain("Turkish list");
    expect(countRole(html, "combobox")).toBe(2);
    expect(html).toContain("Mask");
    expect(html).toContain("Off");
    expect(html).toContain("Their words are not shown");
    expect(byRole(html, "spinbutton")).not.toBeNull();
    expect(html).toContain('value="7"');
    expect(html).toContain("days");
    expect(html).toContain("gone for everyone after this many days (1 to 90)");
  });

  it("says a moderator can still not stop: a modified app can read a held message on its own device", () => {
    expect(render(stateOf([]))).toContain("a modified app can still read one on its own device");
  });
});

describe("saving from the editor", () => {
  it("holds Save and Undo back while nothing changed, and offers both once something did", () => {
    const clean = render(stateOf([]));
    expect(byRole(clean, "button", "Save word filter")?.attrs["aria-disabled"]).toBe("true");
    expect(byRole(clean, "button", "Undo changes")?.attrs["aria-disabled"]).toBe("true");
    const dirty = render(stateOf([{ type: "holdDays", days: 9 }]));
    expect(byRole(dirty, "button", "Save word filter")?.attrs["aria-disabled"]).toBeUndefined();
    expect(byRole(dirty, "button", "Undo changes")?.attrs["aria-disabled"]).toBeUndefined();
    expect(byRole(dirty, "button", "Save word filter")?.attrs["data-variant"]).toBe("primary");
  });

  it("looks busy while the save is out, and takes no second press", () => {
    const html = render(stateOf([{ type: "holdDays", days: 9 }, { type: "saving" }]));
    expect(byRole(html, "button", "Save word filter")?.attrs["aria-busy"]).toBe("true");
    expect(byRole(html, "button", "Undo changes")?.attrs["aria-disabled"]).toBe("true");
  });

  it("keeps only a failed save under the actions (a success is a toast)", () => {
    const edit: EditorAction[] = [{ type: "holdDays", days: 9 }, { type: "saving" }];
    expect(render(stateOf([...edit, { type: "saved", changed: true }]))).not.toContain("Word filter saved.");
    expect(render(stateOf([...edit, { type: "saved", changed: false }]))).not.toContain("Nothing changed.");
    const failed = render(stateOf([...edit, { type: "saveFailed", errorCode: "scoped_rejected" }]));
    expect(failed).toContain("Yappers could not save the word filter.");
    expect(failed).toContain('role="alert"');
  });

  it("warns that another moderator saved meanwhile, with a reload", () => {
    const elsewhere = { ...FILTER, holdDays: 30 };
    const state = stateOf([{ type: "holdDays", days: 9 }, { type: "refreshed", filter: elsewhere }]);
    const html = render(state);
    expect(html).toContain("The word filter changed elsewhere");
    expect(html).toContain("your unsaved changes are lost");
    expect(byRole(html, "button", "Reload")).not.toBeNull();
    expect(render(stateOf([]))).not.toContain("changed elsewhere");
  });
});

describe("in Turkish", () => {
  it("speaks Turkish, with none of the English left", () => {
    const html = render(stateOf([{ type: "input", text: "!!!" }, { type: "add" }]), "tr");
    expect(html).toContain("Kelime filtresi");
    expect(html).toContain("Maskelenen (1)");
    expect(html).toContain("\u0130ncelemeye al\u0131nan (2)");
    expect(html).toContain("Engellenen (1)");
    expect(html).toContain("4 / 1.000 kelime. Her kelime en fazla 64 bayt.");
    expect(html).toContain("Bir kelimede en az bir harf ya da rakam olmal\u0131.");
    expect(html).toContain("Yerle\u015fik listeler");
    expect(byRole(html, "button", "Kelime filtresini kaydet")).not.toBeNull();
    expect(html).not.toContain("Save word filter");
    expect(html).not.toContain("Masked");
  });
});
