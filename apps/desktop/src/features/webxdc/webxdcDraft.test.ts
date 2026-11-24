import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  drainWebxdcDraft,
  mergeWebxdcDraftText,
  peekWebxdcDraft,
  receiveWebxdcDraft,
  subscribeWebxdcDrafts,
} from "./webxdcDraft";

const target = { kind: "dm" as const, peerAccountId: "b".repeat(64) };

function draft(text: string) {
  return {
    instance: "a".repeat(32),
    target,
    text,
    selection: null,
  };
}

beforeEach(() => {
  while (drainWebxdcDraft(target) !== null) {
    // Empty the module's queue between tests.
  }
});

describe("a Yapp's sendToChat draft", () => {
  it("waits for its conversation, then lands once", () => {
    receiveWebxdcDraft(draft("From the app"));
    expect(peekWebxdcDraft(target)?.text).toBe("From the app");
    expect(drainWebxdcDraft(target)?.text).toBe("From the app");
    expect(drainWebxdcDraft(target)).toBeNull();
  });

  it("keeps the reader's text and appends the app's after it", () => {
    expect(mergeWebxdcDraftText("", "From the app")).toBe("From the app");
    expect(mergeWebxdcDraftText("Mine", "From the app")).toBe("Mine\nFrom the app");
    expect(mergeWebxdcDraftText("Mine", "")).toBe("Mine");
  });

  it("leaves other conversations' drafts alone", () => {
    receiveWebxdcDraft(draft("For Aiko"));
    const other = { kind: "dm" as const, peerAccountId: "c".repeat(64) };
    expect(peekWebxdcDraft(other)).toBeNull();
    expect(peekWebxdcDraft(target)?.text).toBe("For Aiko");
  });

  it("tells a mounted composer when a new draft arrives", () => {
    const heard = vi.fn();
    const stop = subscribeWebxdcDrafts(heard);
    receiveWebxdcDraft(draft("New"));
    expect(heard).toHaveBeenCalledOnce();
    stop();
    receiveWebxdcDraft(draft("Later"));
    expect(heard).toHaveBeenCalledOnce();
  });
});
