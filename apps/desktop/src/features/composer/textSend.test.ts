// The send flow (`textSend.ts`) under the send queue's invariants: Enter order, one request per
// message, the draft let go only once kept.

import { describe, expect, it } from "vitest";

import { createConversationDrafts } from "./conversationDrafts";
import { createTextSends, type TextSendFlow } from "./textSend";

const KEY = "space:s:c";

function deferred<T = void>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((ok, fail) => { resolve = ok; reject = fail; });
  return { promise, resolve, reject };
}

function setup() {
  const drafts = createConversationDrafts();
  let counter = 0;
  const sends = createTextSends(drafts, () => `request-${(counter += 1)}`);
  const kept: [string, string][] = [];
  const forgotten: string[] = [];
  const flow = (options: {
    keep?: (requestId: string, text: string) => Promise<unknown>;
    check?: () => Promise<boolean>;
    intent?: (text: string) => string;
    forget?: (requestId: string) => Promise<unknown>;
  } = {}): TextSendFlow => ({
    key: KEY,
    ...(options.check === undefined ? {} : { check: options.check }),
    forget: options.forget ?? (async (requestId) => { forgotten.push(requestId); }),
    prepare: (submission) => ({
      intent: options.intent?.(submission.text) ?? submission.text,
      keep: async (requestId) => {
        await options.keep?.(requestId, submission.text);
        kept.push([requestId, submission.text]);
      },
    }),
  });
  return { drafts, sends, kept, forgotten, flow, text: () => drafts.read(KEY).text, type: (text: string) => drafts.type(KEY, text) };
}

describe("a text send", () => {
  it("has nothing to send from an empty draft", async () => {
    const { sends, flow } = setup();
    expect(await sends.send(flow())).toBe("empty");
  });

  it("sends a second Enter during a slow keep as its own message, after the first (inherited)", async () => {
    const { sends, flow, kept, text, type } = setup();
    const slow = deferred();
    type("one");
    const first = sends.send(flow({ keep: () => slow.promise }));
    type(`${text()}two`);
    const second = sends.send(flow());
    await Promise.resolve();
    expect(kept).toEqual([]);
    slow.resolve();
    expect(await first).toBe("sent");
    expect(await second).toBe("sent");
    expect(kept.map(([, sent]) => sent)).toEqual(["one", "two"]);
    expect(text()).toBe("");
  });

  it("keeps in Enter order whichever check answers first (finding 4)", async () => {
    const { sends, flow, kept, text, type } = setup();
    const firstCheck = deferred<boolean>();
    type("go");
    const first = sends.send(flow({ check: () => firstCheck.promise }));
    type(`${text()}goodbye`);
    const second = sends.send(flow({ check: async () => true }));
    await Promise.resolve();
    await Promise.resolve();
    expect(kept).toEqual([]);
    firstCheck.resolve(true);
    await Promise.all([first, second]);
    expect(kept.map(([, sent]) => sent)).toEqual(["go", "goodbye"]);
  });

  it("gives a blocked message back without settling an unsettled request (finding 3)", async () => {
    const { sends, flow, kept, text, type } = setup();
    type("hello");
    await expect(sends.send(flow({ keep: async () => { throw { code: "pending_send_storage_failed" }; } }))).rejects.toBeDefined();
    expect(sends.unsettled(KEY)).toEqual(["request-1"]);
    expect(await sends.send(flow({ check: async () => false }))).toBe("blocked");
    expect(text()).toBe("hello");
    expect(sends.unsettled(KEY)).toEqual(["request-1"]);
    expect(await sends.send(flow())).toBe("sent");
    expect(kept).toEqual([["request-1", "hello"]]);
    expect(sends.unsettled(KEY)).toEqual([]);
  });

  it("discards an unsettled request before keeping another intent, and holds the message while it cannot", async () => {
    const { sends, flow, kept, forgotten, type, text } = setup();
    type("hello");
    await expect(sends.send(flow({ keep: async () => { throw { code: "x" }; } }))).rejects.toBeDefined();
    type("hello, fixed");
    await expect(sends.send(flow({ forget: async () => { throw { code: "pending_send_storage_failed" }; } })))
      .rejects.toEqual({ code: "pending_send_storage_failed" });
    expect(text()).toBe("hello, fixed");
    expect(kept).toEqual([]);
    expect(sends.unsettled(KEY)).toEqual(["request-1"]);
    expect(await sends.send(flow())).toBe("sent");
    expect(forgotten).toEqual(["request-1"]);
    expect(kept).toEqual([["request-2", "hello, fixed"]]);
  });

  it("shares an erasure's pending discard with Enter even if the same text was retyped", async () => {
    const { sends, flow, kept, forgotten, type } = setup();
    const deleting = deferred();
    type("same");
    await expect(sends.send(flow({
      keep: async () => { throw Error("lost response"); },
      forget: async id => { forgotten.push(id); await deleting.promise; },
    }))).rejects.toThrow("lost response");
    type("");
    type("same");
    const retry = sends.send(flow());
    await Promise.resolve();
    await Promise.resolve();
    expect(forgotten).toEqual(["request-1"]);
    expect(kept).toEqual([]);
    deleting.resolve();
    expect(await retry).toBe("sent");
    expect(kept).toEqual([["request-2", "same"]]);
  });

  it("lets go of the draft only once the keep resolves (finding 5)", async () => {
    const { sends, flow, text, type } = setup();
    const slow = deferred();
    type("go");
    const sending = sends.send(flow({ keep: () => slow.promise }));
    await Promise.resolve();
    expect(text()).toBe("go\n");
    slow.resolve();
    await sending;
    expect(text()).toBe("");
  });
});

it("keeps a message sent just before its conversation's draft was forgotten", async () => {
  const { drafts, sends, flow, kept, text, type } = setup();
  const check = deferred<boolean>();
  type("on its way");
  const sending = sends.send(flow({ check: () => check.promise }));
  drafts.forget(KEY);
  check.resolve(true);
  expect(await sending).toBe("sent");
  expect(kept.map(([, sent]) => sent)).toEqual(["on its way"]);
  expect(text()).toBe("");
});
