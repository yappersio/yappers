import { describe, expect, it } from "vitest";

import type { ComposerKey } from "../../shared/ui/composite/sendMorphModel";

import { dmEditorAction } from "./DmMessageEditor";

function key(overrides: Partial<ComposerKey>): ComposerKey {
  return {
    key: "Enter",
    shiftKey: false,
    ctrlKey: false,
    altKey: false,
    metaKey: false,
    isComposing: false,
    keyCode: 13,
    ...overrides,
  };
}

describe("the DM editor's keys", () => {
  it("cancels and saves on the keys it owns", () => {
    expect(dmEditorAction(key({ key: "Escape", keyCode: 27 }), false)).toBe("cancel");
    expect(dmEditorAction(key({}), false)).toBe("save");
  });

  it("never cancels or saves when WebKit sends keyCode 229 for an IME commit", () => {
    expect(dmEditorAction(key({ key: "Escape", keyCode: 229 }), false)).toBeNull();
    expect(dmEditorAction(key({ key: "Enter", keyCode: 229 }), false)).toBeNull();
  });

  it("leaves Enter to a phone's own newline and keeps Shift+Enter a newline", () => {
    expect(dmEditorAction(key({}), true)).toBeNull();
    expect(dmEditorAction(key({ shiftKey: true }), false)).toBeNull();
  });
});
