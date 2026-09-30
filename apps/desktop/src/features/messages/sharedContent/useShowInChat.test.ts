import { describe, expect, it, vi } from "vitest";

import { scopedShowResult } from "./ScopedSharedContent";
import { showInChatNote } from "./useShowInChat";

const text = {
  jumpMissing: "That message is no longer here.",
  jumpFailed: "That message couldn't be opened. Try again.",
  jumpFurther: "That message is further back.",
  keepLoading: "Keep loading",
};

describe("showInChatNote", () => {
  it("says nothing while the message is being found", () => {
    expect(showInChatNote("busy", text, vi.fn())).toBeNull();
  });

  it("says why a message could not be shown", () => {
    expect(showInChatNote("missing", text, vi.fn())).toEqual({ text: text.jumpMissing, action: null });
    expect(showInChatNote("failed", text, vi.fn())).toEqual({ text: text.jumpFailed, action: null });
  });

  it("offers to keep loading for a message further back than one attempt reads", () => {
    const again = vi.fn();
    const note = showInChatNote("further", text, again);
    expect(note?.text).toBe(text.jumpFurther);
    expect(note?.action?.label).toBe("Keep loading");
    note?.action?.onAction();
    expect(again).toHaveBeenCalledTimes(1);
  });
});

describe("scopedShowResult", () => {
  it("names how a channel's jump ended in the panel's words", () => {
    expect(scopedShowResult("loaded")).toBe("shown");
    expect(scopedShowResult("notLoaded")).toBe("further");
    expect(scopedShowResult("missing")).toBe("missing");
    expect(scopedShowResult("failed")).toBe("failed");
    expect(scopedShowResult("stale")).toBe("stale");
  });
});
