// Finding #63: after Enter the sent text stayed in the composer or came back, and Enter sent it again.
// Each case drives the send flow both composers use (`ScopedComposer`, `MessageComposer`) with a
// field and a kept draft as the components hold them, a keep that answers when the test says so,
// and the input the keyboard (or an IME) delivers meanwhile.

import { describe, expect, it } from "vitest";

import { createSentDrafts, SENT_ECHO_MS, type DraftSlot, type SentDrafts } from "./textSend";

const SENT = "kanka cozunurluk kısmıs ya";
const KEY = "space:channel";

function slot(initial: string): DraftSlot & { value: string } {
  const held = {
    value: initial,
    update(change: (current: string) => string) {
      held.value = change(held.value);
    },
  };
  return held;
}

function deferred() {
  let resolve!: () => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<void>((ok, fail) => { resolve = ok; reject = fail; });
  return { promise, resolve, reject };
}

/** One composer: its field, its kept draft, a clock and the keyboard. */
function composer() {
  let clock = 1_000;
  const sent: SentDrafts = createSentDrafts(() => clock);
  let current = true;
  const field = slot(SENT);
  const kept = slot(SENT);
  return {
    sent,
    field,
    kept,
    tick(ms: number) { clock += ms; },
    leave() { current = false; },
    /** A keystroke or an IME commit: the field's change as the composer's onValueChange takes it. */
    type(next: string) {
      field.value = sent.input(KEY, field.value, next);
      kept.value = field.value;
    },
    /** Enter: what the composer submits, with a keep that answers when `ack` settles. */
    enter(ack: Promise<void> | (() => Promise<void>)) {
      const submitted = field.value;
      if (submitted.trim().length === 0) return Promise.resolve("empty" as const);
      return sent.send({
        key: KEY,
        submitted,
        field,
        kept,
        isCurrent: () => current,
        keep: () => (typeof ack === "function" ? ack() : ack),
        now: () => clock,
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
    expect(view.field.value.includes(SENT)).toBe(false);
  });

  it("keeps only the new words when they were typed onto the sent text before it cleared", async () => {
    const view = composer();
    const ack = deferred();
    // The keyboard's input landed in the same frame as Enter, onto the text the field still showed.
    view.field.value = `${SENT} compresslemis`;
    const sending = view.sent.send({
      key: KEY, submitted: SENT, field: view.field, kept: view.kept,
      isCurrent: () => true, keep: () => ack.promise, now: () => 0,
    });
    ack.resolve();
    await sending;
    expect(view.field.value).toBe("compresslemis");
  });

  it("does not let a draft write of the pre-send text, landing while the send is kept, restore it", async () => {
    const view = composer();
    const ack = deferred();
    const sending = view.enter(ack.promise);
    // An older render's draft write lands after the clear.
    view.kept.value = SENT;
    expect(view.sent.restore(KEY, view.kept.value)).toBe("");
    ack.resolve();
    await sending;
    view.tick(SENT_ECHO_MS - 1);
    expect(view.sent.restore(KEY, view.kept.value)).toBe("");
  });

  it("drops an IME's composition end that re-commits the sent text after the clear", async () => {
    const view = composer();
    const ack = deferred();
    const sending = view.enter(ack.promise);
    view.type(SENT);
    expect(view.field.value).toBe("");
    ack.resolve();
    await sending;
    view.tick(200);
    view.type(`${SENT}\n`);
    expect(view.field.value).toBe("");
    // Enter on the empty field sends nothing.
    expect(await view.enter(Promise.resolve())).toBe("empty");
  });

  it("still lets the same words be typed again, key by key, as a new message", async () => {
    const view = composer();
    await view.enter(Promise.resolve());
    view.tick(100);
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
    // The channel's composer mounts again and reads its kept draft.
    expect(view.sent.restore(KEY, view.kept.value)).toBe("");
    ack.resolve();
    await sending;
    expect(view.kept.value).toBe("");
  });

  it("gives the text back when the keep fails, in the field or in the kept draft of a channel left", async () => {
    const here = composer();
    const failed = deferred();
    const sending = here.enter(failed.promise);
    here.type("next");
    failed.reject(new Error("store refused"));
    await expect(sending).rejects.toThrow("store refused");
    expect(here.field.value).toBe(`${SENT}\nnext`);

    const left = composer();
    const failedAway = deferred();
    const away = left.enter(failedAway.promise);
    left.leave();
    failedAway.reject(new Error("store refused"));
    await expect(away).rejects.toThrow("store refused");
    expect(left.sent.restore(KEY, left.kept.value)).toBe(SENT);
  });

  it("sends once however slow the acknowledgement: Enter meanwhile has nothing to send, and a second send waits", async () => {
    const view = composer();
    const ack = deferred();
    const sends: string[] = [];
    const first = view.enter(ack.promise.then(() => { sends.push("first"); }));
    view.tick(5_000);
    expect(view.field.value).toBe("");
    expect(await view.enter(Promise.resolve())).toBe("empty");
    view.type("another");
    expect(await view.enter(() => { sends.push("second"); return Promise.resolve(); })).toBe("busy");
    expect(view.field.value).toBe("another");
    ack.resolve();
    await first;
    expect(sends).toEqual(["first"]);
    expect(view.field.value).toBe("another");
  });
});
