// Finding #63: after Enter the sent text stayed in the composer or came back, and Enter sent it again.
// G0: a send given back while its chat was left or reopened lost what was typed since, or came back
// in a composer that could no longer show it. Each case drives the send flow both composers use
// (`ScopedComposer`, `MessageComposer`): a field registered while it shows the chat and a kept draft,
// both carrying the revision they were written under as the components hold them, a keep that
// answers when the test says so, and the keyboard's or an IME's input meanwhile.

import { describe, expect, it } from "vitest";

import { plainDraft, type ComposerDraft } from "./composerDraft";
import { createCompositionCut } from "./compositionCut";
import { createTextSends, type DraftCause, type DraftField, type KeptDraft, type RevisedDraft, type TextSends } from "./textSend";

const SENT = "kanka cozunurluk kısmıs ya";
const KEY = "space:channel";

function deferred() {
  let resolve!: () => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<void>((ok, fail) => { resolve = ok; reject = fail; });
  return { promise, resolve, reject };
}

/** A chat's kept draft, refusing a write made under an older revision as `keepScopedDraft`/`keepDmDraft` do. */
function keptStore(sends: TextSends, opening: string) {
  const store: { draft: RevisedDraft | undefined } = { draft: { value: opening, revision: sends.current(KEY) } };
  const write = (draft: ComposerDraft, revision: number) => {
    if (!sends.accepts(KEY, revision)) return;
    store.draft = draft.text.length === 0 ? undefined : { value: draft.text, references: draft.references, revision };
  };
  const kept: KeptDraft = { read: () => sends.restore(KEY, store.draft), write };
  return { store, kept, write };
}

/** One composer: its field (registered while it shows the chat), the chat's kept draft, the keyboard and an IME. */
function composer(sends: TextSends = createTextSends(), shared?: ReturnType<typeof keptStore>) {
  const composition = createCompositionCut();
  const { store, kept, write } = shared ?? keptStore(sends, SENT);
  let shown = true;
  const opening = sends.restore(KEY, store.draft).text;
  const field = {
    value: opening,
    revision: sends.current(KEY),
    update(change: (current: ComposerDraft) => ComposerDraft, revision: number, cause?: DraftCause) {
      if (!shown) return false;
      // As both composers: the clear at Enter cuts an open composition, a given-back draft does not.
      if (cause !== "returned") composition.cut();
      field.value = change(plainDraft(field.value)).text;
      field.revision = revision;
      write(plainDraft(field.value), revision);
      return true;
    },
  } satisfies DraftField & { value: string; revision: number };
  const detach = sends.attach(KEY, field);
  return {
    sends,
    field,
    store,
    shared: { store, kept, write },
    composition,
    /** A write of the kept draft, under the revision its writer saw. */
    write: (value: string, revision: number) => write(plainDraft(value), revision),
    /** The composer goes (a channel switch, Activity hiding it). */
    leave() { shown = false; detach(); },
    /** The composer mounting again for the chat: what its field starts with. */
    remount() { return sends.restore(KEY, store.draft).text; },
    /** A keystroke, a paste or an IME commit: the field's change as onValueChange takes it. */
    type(next: string) {
      if (!composition.accepts()) return;
      field.value = next;
      write(plainDraft(next), field.revision);
    },
    /** Enter: what the composer submits, with a keep that answers when `ack` settles. */
    enter(ack: Promise<void> | (() => Promise<void>), more: { check?: () => Promise<boolean>; requests?: string[]; forgotten?: string[] } = {}) {
      const submitted = field.value;
      if (submitted.trim().length === 0) return Promise.resolve("empty" as const);
      return sends.send({
        key: KEY,
        submitted: plainDraft(submitted),
        kept,
        ...(more.check === undefined ? {} : { check: more.check }),
        forget: (requestId) => { more.forgotten?.push(requestId); },
        keep: (requestId) => {
          more.requests?.push(requestId);
          return typeof ack === "function" ? ack() : ack;
        },
      });
    },
  };
}

describe("a sent text never comes back (finding #63)", () => {
  it("clears at Enter, so typing straight after it begins the next message", async () => {
    const view = composer();
    const ack = deferred();
    const sending = view.enter(ack.promise);
    expect(view.field.value).toBe("");
    view.type(" ");
    view.type(" compresslemis");
    ack.resolve();
    expect(await sending).toBe("sent");
    expect(view.field.value).toBe(" compresslemis");
    expect(view.store.draft?.value).toBe(" compresslemis");
  });

  it("keeps only the new words when they were typed onto the sent text before it cleared", async () => {
    const view = composer();
    const ack = deferred();
    // The keyboard's input landed between Enter and the clear, onto the text the field still showed.
    view.field.value = `${SENT} compresslemis`;
    const sending = view.sends.send({ key: KEY, submitted: plainDraft(SENT), kept: view.shared.kept, keep: () => ack.promise });
    ack.resolve();
    await sending;
    expect(view.field.value).toBe("compresslemis");
  });

  it("ignores a draft write of the pre-send text that lands while the send is kept", async () => {
    const view = composer();
    const before = view.field.revision;
    const ack = deferred();
    const sending = view.enter(ack.promise);
    // An older render's or callback's write, made under the revision before the send.
    view.write(SENT, before);
    expect(view.store.draft).toBeUndefined();
    expect(view.remount()).toBe("");
    ack.resolve();
    await sending;
    view.write(SENT, before);
    expect(view.remount()).toBe("");
  });

  it("does not restore a kept draft written before the send", () => {
    const sends = createTextSends();
    const stale: RevisedDraft = { value: SENT, revision: sends.current(KEY) };
    const { kept } = keptStore(sends, "");
    void sends.send({ key: KEY, submitted: plainDraft(SENT), kept, keep: () => new Promise(() => undefined) });
    expect(sends.restore(KEY, stale).text).toBe("");
    expect(sends.restore(KEY, { value: "typed since", revision: sends.current(KEY) }).text).toBe("typed since");
  });

  it("drops an IME's commit of the composition that was open at the send, and counts typing after it", async () => {
    const view = composer();
    view.composition.start();
    const ack = deferred();
    const sending = view.enter(ack.promise);
    // The keyboard commits the composing word, then the whole line, into the cleared field.
    view.type("ya");
    view.composition.end();
    view.type(SENT);
    expect(view.field.value).toBe("");
    view.composition.settle();
    ack.resolve();
    await sending;
    expect(await view.enter(Promise.resolve())).toBe("empty");
    // A composition begun after the clear is typing.
    view.composition.start();
    view.type("yeni");
    view.composition.end();
    view.composition.settle();
    expect(view.field.value).toBe("yeni");
  });

  it("keeps a whole paste that begins with the message just sent", async () => {
    const view = composer();
    await view.enter(Promise.resolve());
    view.type(`${SENT} and the rest of the note`);
    expect(view.field.value).toBe(`${SENT} and the rest of the note`);
    expect(view.remount()).toBe(`${SENT} and the rest of the note`);
  });

  it("still lets the same words be typed again, key by key, as a new message", async () => {
    const view = composer();
    await view.enter(Promise.resolve());
    let typed = "";
    for (const character of SENT) {
      typed += character;
      view.type(typed);
    }
    expect(view.field.value).toBe(SENT);
  });

  it("finds an empty draft when the channel is opened again while the send is still being kept", async () => {
    const view = composer();
    const ack = deferred();
    const sending = view.enter(ack.promise);
    view.leave();
    expect(view.remount()).toBe("");
    ack.resolve();
    await sending;
    expect(view.remount()).toBe("");
  });

  it("gives the text back when the keep fails, in the field or in the kept draft of a channel left", async () => {
    const here = composer();
    const failed = deferred();
    const sending = here.enter(failed.promise);
    here.type("next");
    failed.reject(new Error("store refused"));
    await expect(sending).rejects.toThrow("store refused");
    expect(here.field.value).toBe(`${SENT}\nnext`);
    expect(here.remount()).toBe(`${SENT}\nnext`);

    const left = composer();
    const failedAway = deferred();
    const away = left.enter(failedAway.promise);
    left.leave();
    failedAway.reject(new Error("store refused"));
    await expect(away).rejects.toThrow("store refused");
    expect(left.remount()).toBe(SENT);
  });

  it("sends once however slow the keep: Enter meanwhile has nothing to send, and a new message goes as its own", async () => {
    const view = composer();
    const ack = deferred();
    const sends: string[] = [];
    const first = view.enter(ack.promise.then(() => { sends.push("first"); }));
    expect(view.field.value).toBe("");
    expect(await view.enter(Promise.resolve())).toBe("empty");
    // The inherited edge case: a second Enter during a slow keep used to do nothing at all.
    view.type("another");
    expect(await view.enter(() => { sends.push("another"); return Promise.resolve(); })).toBe("sent");
    expect(view.field.value).toBe("");
    ack.resolve();
    await first;
    expect(sends).toEqual(["another", "first"]);
    expect(view.field.value).toBe("");
  });
});

describe("a send whose chat was left or reopened meanwhile (G0)", () => {
  it("keeps what was typed after Enter when the chat was left and the keep is accepted (finding 3)", async () => {
    const view = composer();
    const ack = deferred();
    const sending = view.enter(ack.promise);
    view.type("next message");
    view.leave();
    ack.resolve();
    await sending;
    expect(view.remount()).toBe("next message");
  });

  it("gives the text back ahead of what was typed after Enter when the chat was left (finding 3)", async () => {
    const view = composer();
    const refused = deferred();
    const sending = view.enter(refused.promise);
    view.type("second");
    view.leave();
    refused.reject({ code: "pending_sends_full" });
    await expect(sending).rejects.toEqual({ code: "pending_sends_full" });
    expect(view.remount()).toBe(`${SENT}\nsecond`);
  });

  it("never shows an accepted send again in the composer that reopened during its keep (finding 2)", async () => {
    const first = composer();
    const ack = deferred();
    const keeps: string[] = [];
    const sending = first.enter(ack.promise.then(() => { keeps.push(SENT); }));
    first.leave();
    const reopened = composer(first.sends, first.shared);
    expect(reopened.field.value).toBe("");
    ack.resolve();
    await sending;
    expect(reopened.field.value).toBe("");
    expect(await reopened.enter(Promise.resolve())).toBe("empty");
    expect(keeps).toEqual([SENT]);
  });

  it("gives a refused send back into the composer that reopened during its keep (finding 2)", async () => {
    const first = composer();
    const refused = deferred();
    const sending = first.enter(refused.promise);
    first.leave();
    const reopened = composer(first.sends, first.shared);
    reopened.type("typed here");
    refused.reject({ code: "pending_send_storage_failed" });
    await expect(sending).rejects.toEqual({ code: "pending_send_storage_failed" });
    expect(reopened.field.value).toBe(`${SENT}\ntyped here`);
    expect(reopened.remount()).toBe(`${SENT}\ntyped here`);
  });
});

describe("the check and the keep belong to one send (G0 findings 1 and 4)", () => {
  it.each(["first check first", "second check first"])(
    "sends each submission once and leaves the next draft whole when a check answers late (%s)",
    async (order) => {
      const first = composer();
      first.type("go");
      const checkFirst = deferred();
      const keeps: string[] = [];
      const sending = first.enter(() => { keeps.push("go"); return Promise.resolve(); },
        { check: () => checkFirst.promise.then(() => true) });
      // The channel is left and opened again while the check is out: its field is empty.
      first.leave();
      const reopened = composer(first.sends, first.shared);
      expect(reopened.field.value).toBe("");
      expect(await reopened.enter(Promise.resolve())).toBe("empty");
      reopened.type("goodbye");
      const checkSecond = deferred();
      const second = reopened.enter(() => { keeps.push("goodbye"); return Promise.resolve(); },
        { check: () => checkSecond.promise.then(() => true) });
      reopened.type("next");
      if (order === "first check first") { checkFirst.resolve(); await sending; checkSecond.resolve(); await second; }
      else { checkSecond.resolve(); await second; checkFirst.resolve(); await sending; }
      expect([...keeps].sort()).toEqual(["go", "goodbye"]);
      expect(reopened.field.value).toBe("next");
      expect(reopened.remount()).toBe("next");
    },
  );

  it("gives a draft the check stopped back, without keeping it", async () => {
    const view = composer();
    const keeps: string[] = [];
    view.type("blocked words");
    const outcome = await view.enter(() => { keeps.push("x"); return Promise.resolve(); }, { check: async () => false });
    expect(outcome).toBe("blocked");
    expect(keeps).toEqual([]);
    expect(view.field.value).toBe("blocked words");
  });

  it("keeps a composition begun after Enter when the refused draft comes back (finding 4)", async () => {
    for (const commit of ["with compositionend", "after compositionend"]) {
      const view = composer();
      view.type("first");
      const refused = deferred();
      const sending = view.enter(refused.promise);
      expect(view.field.value).toBe("");
      view.composition.start();
      view.type("ka");
      refused.reject({ code: "pending_sends_full" });
      await expect(sending).rejects.toEqual({ code: "pending_sends_full" });
      expect(view.field.value).toBe("first\nka");
      view.composition.end();
      if (commit === "after compositionend") view.composition.settle();
      view.type("first\nか");
      view.composition.settle();
      expect(view.field.value).toBe("first\nか");
    }
  });
});

describe("a given-back draft keeps its send request (inherited edge case: a keep reported failed after it committed)", () => {
  it("goes again under the same request id when sent unchanged, so a committed keep is the same message", async () => {
    let next = 0;
    const view = composer(createTextSends(() => `request-${(next += 1)}`));
    view.type("hello");
    const requests: string[] = [];
    const forgotten: string[] = [];
    await expect(view.enter(Promise.reject({ code: "pending_send_storage_failed" }), { requests, forgotten })).rejects.toBeDefined();
    expect(view.field.value).toBe("hello");
    await view.enter(Promise.resolve(), { requests, forgotten });
    expect(requests).toEqual(["request-1", "request-1"]);
    expect(forgotten).toEqual([]);
  });

  it("lets the earlier request go when the given-back draft is sent changed", async () => {
    let next = 0;
    const view = composer(createTextSends(() => `request-${(next += 1)}`));
    view.type("hello");
    const requests: string[] = [];
    const forgotten: string[] = [];
    await expect(view.enter(Promise.reject({ code: "pending_send_storage_failed" }), { requests, forgotten })).rejects.toBeDefined();
    view.type("hello again");
    await view.enter(Promise.resolve(), { requests, forgotten });
    expect(requests).toEqual(["request-1", "request-2"]);
    expect(forgotten).toEqual(["request-1"]);
  });
});
