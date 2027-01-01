// The conversation's draft (G0): Enter locks what it takes until the device keeps it; typing goes on
// after it; picks and edits move references exactly.

import { describe, expect, it } from "vitest";

import type { SpaceReference } from "../../state/sendIntents";

import { createConversationDrafts, freeDraft } from "./conversationDrafts";
import { createCompositionCut } from "./compositionCut";

const KEY = "space:s:c";
const ref = (start: number, name: string, id: string): SpaceReference => ({ start, end: start + 1 + name.length, kind: "channel", id });

describe("a conversation's draft", () => {
  it("ignores a submitted IME commit, then accepts a new composition even in the same task", () => {
    const cut = createCompositionCut();
    const drafts = createConversationDrafts();
    const input = (text: string) => { if (cut.accepts()) drafts.setFree(KEY, text); };
    cut.start();
    input("first");
    const sent = drafts.submit(KEY)!;
    cut.cut();
    cut.end();
    input("first");
    expect(freeDraft(drafts.read(KEY)).text).toBe("");
    cut.start();
    input("ka");
    expect(freeDraft(drafts.read(KEY)).text).toBe("ka");
    drafts.accept(KEY, sent.id);
    cut.end();
    input("か");
    expect(drafts.read(KEY).text).toBe("か");
  });

  it("keeps a later pick in field coordinates when an earlier submission settles", () => {
    const drafts = createConversationDrafts();
    drafts.setFree(KEY, "first");
    const sent = drafts.submit(KEY)!;
    drafts.setFree(KEY, "#ne hi");
    drafts.replace(KEY, 0, 4, "#news ", { reference: ref(0, "news", "n") });
    drafts.accept(KEY, sent.id);
    expect(freeDraft(drafts.read(KEY))).toEqual({ text: "#news hi", references: [ref(0, "news", "n")] });
  });
  it("never evicts an unsent draft to make room for completed picks", () => {
    const drafts = createConversationDrafts();
    drafts.type("dm", "important");
    for (let i = 0; i < 201; i++) {
      const key = String(i);
      const add = { reference: { start: 0, end: 4, kind: "member" as const, id: "a" } };
      drafts.replace(key, 0, 0, "@Ann ", add);
      drafts.accept(key, drafts.submit(key)!.id);
    }
    expect(drafts.read("dm").text).toBe("important");
  });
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

it("lets a submission go on to the device after its draft was forgotten, and never brings its text back", () => {
  const drafts = createConversationDrafts();
  drafts.type(KEY, "one");
  const first = drafts.submit(KEY)!;
  drafts.type(KEY, `${drafts.read(KEY).text}two`);
  const second = drafts.submit(KEY)!;
  drafts.type(KEY, `${drafts.read(KEY).text}unsent`);
  drafts.forget(KEY);
  expect(drafts.read(KEY)).toMatchObject({ text: "", pending: [] });
  expect([first, second].map(({ id }) => drafts.isPending(KEY, id))).toEqual([true, true]);

  drafts.accept(KEY, first.id);
  expect(drafts.isPending(KEY, first.id)).toBe(false);
  drafts.type(KEY, "new");
  const third = drafts.submit(KEY)!;
  drafts.release(KEY, second.id);
  // The refused one stays forgotten; the later one, which may not overtake it, is draft text again.
  expect(drafts.isPending(KEY, second.id)).toBe(false);
  expect(drafts.isPending(KEY, third.id)).toBe(false);
  expect(drafts.read(KEY)).toMatchObject({ text: "new", pending: [] });
});

it("forgets every draft under a prefix and no other", () => {
  const drafts = createConversationDrafts();
  for (const key of ["space:a:1", "space:a:2", "space:ab:1", "dm:a"]) drafts.type(key, "text");
  drafts.forgetUnder("space:a:");
  expect(["space:a:1", "space:a:2", "space:ab:1", "dm:a"].map((key) => drafts.read(key).text)).toEqual(["", "", "text", "text"]);
});
