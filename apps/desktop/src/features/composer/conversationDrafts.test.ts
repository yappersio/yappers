// The conversation's draft (G0): Enter locks what it takes until the device keeps it; typing goes on
// after it; picks and edits move references exactly.

import { describe, expect, it } from "vitest";

import type { SpaceReference } from "../../state/sendIntents";

import { createConversationDrafts, freeDraft } from "./conversationDrafts";

const KEY = "space:s:c";
const ref = (start: number, name: string, id: string): SpaceReference => ({ start, end: start + 1 + name.length, kind: "channel", id });

describe("a conversation's draft", () => {
  it("locks what Enter took until it is kept, and keeps typing after it", () => {
    const drafts = createConversationDrafts();
    drafts.type(KEY, "first");
    const submission = drafts.submit(KEY)!;
    expect(submission).toMatchObject({ text: "first", draft: { text: "first" } });
    expect(drafts.read(KEY).text).toBe("first\n");
    // Nothing in the locked text changes, and Enter has nothing more to take.
    expect(drafts.type(KEY, "firs\n")).toBe(false);
    expect(drafts.type(KEY, "")).toBe(false);
    expect(drafts.submit(KEY)).toBeNull();
    expect(drafts.type(KEY, "first\nsecond")).toBe(true);
    expect(freeDraft(drafts.read(KEY)).text).toBe("second");
    drafts.accept(KEY, submission.id);
    expect(drafts.read(KEY)).toMatchObject({ text: "second", pending: [] });
  });

  it("drops what a keyboard left after Enter once the message is kept (#63)", () => {
    const drafts = createConversationDrafts();
    drafts.type(KEY, "sent");
    const submission = drafts.submit(KEY)!;
    drafts.type(KEY, "sent\n\n");
    drafts.accept(KEY, submission.id);
    expect(drafts.read(KEY).text).toBe("");
  });

  it("gives a refused submission back ahead of what was typed since, with its references", () => {
    const drafts = createConversationDrafts();
    drafts.replace(KEY, 0, 0, "#staff ", { reference: ref(0, "staff", "s") });
    const submission = drafts.submit(KEY)!;
    drafts.type(KEY, `${drafts.read(KEY).text}typed`);
    drafts.release(KEY, submission.id);
    expect(drafts.read(KEY)).toMatchObject({ text: "#staff \ntyped", references: [ref(0, "staff", "s")], pending: [] });
    // Nothing typed since: the line break Enter added goes too.
    const again = drafts.submit(KEY)!;
    drafts.release(KEY, again.id);
    expect(drafts.read(KEY).text).toBe("#staff \ntyped");
  });

  it("gives a later submission back with an earlier refused one, so neither overtakes the other", () => {
    const drafts = createConversationDrafts();
    drafts.type(KEY, "one");
    const one = drafts.submit(KEY)!;
    drafts.type(KEY, "one\ntwo");
    const two = drafts.submit(KEY)!;
    drafts.release(KEY, one.id);
    expect(drafts.isPending(KEY, two.id)).toBe(false);
    expect(drafts.read(KEY)).toMatchObject({ text: "one\ntwo", pending: [] });
  });

  it("moves every later span by exactly a pick's own replacement (finding 1)", () => {
    const drafts = createConversationDrafts();
    drafts.type(KEY, "#ne hi ");
    drafts.replace(KEY, 7, 7, "#staff ", { reference: ref(7, "staff", "s") });
    // "#ne " becomes "#news ": the replacement runs to the space the picker swallows.
    drafts.replace(KEY, 0, 4, "#news ", { reference: ref(0, "news", "n") });
    expect(drafts.read(KEY)).toMatchObject({ text: "#news hi #staff ", references: [ref(0, "news", "n"), ref(9, "staff", "s")] });
  });

  it("is dropped whole for a purged chat, waiting submissions and all", () => {
    const drafts = createConversationDrafts();
    drafts.type(KEY, "secret");
    drafts.submit(KEY);
    drafts.forget(KEY);
    expect(drafts.read(KEY)).toMatchObject({ text: "", pending: [] });
  });
});
