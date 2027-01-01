import { describe, expect, it } from "vitest";

import type { ComposerReply } from "./replyModel";
import { createComposerReplies } from "./replyStore";

function reply(targetId: string): ComposerReply {
  return {
    targetId,
    authorAccountId: "b".repeat(64),
    authorName: "Aiko",
    own: false,
    excerpt: `about ${targetId}`,
    hasAttachments: false,
  };
}

describe("the reply a reader has begun", () => {
  it("waits for a composer that takes replies, and is refused without one", () => {
    const replies = createComposerReplies();
    expect(replies.begin("space:general", reply("m1"))).toBe(false);
    expect(replies.store.getState().replies).toEqual({});

    const detach = replies.attach("space:general");
    expect(replies.begin("space:general", reply("m1"))).toBe(true);
    expect(replies.store.getState().replies["space:general"]?.targetId).toBe("m1");
    detach();
    // The composer went (a channel the reader may no longer write in): no new reply, the old one waits.
    expect(replies.begin("space:general", reply("m2"))).toBe(false);
    expect(replies.store.getState().replies["space:general"]?.targetId).toBe("m1");
  });

  it("keeps one reply per conversation, and a new one replaces it", () => {
    const replies = createComposerReplies();
    replies.attach("a");
    replies.attach("b");
    replies.begin("a", reply("m1"));
    replies.begin("b", reply("m2"));
    replies.begin("a", reply("m3"));
    const state = replies.store.getState().replies;
    expect(Object.keys(state)).toEqual(["b", "a"]);
    expect(state.a?.targetId).toBe("m3");
    expect(state.b?.targetId).toBe("m2");
  });

  it("gives the same message a new reply object each time, so the composer notices the second click", () => {
    const replies = createComposerReplies();
    replies.attach("a");
    replies.begin("a", reply("m1"));
    const first = replies.store.getState().replies.a;
    replies.begin("a", reply("m1"));
    expect(replies.store.getState().replies.a).not.toBe(first);
  });

  it("is cleared by the composer, and clearing what is not there changes nothing", () => {
    const replies = createComposerReplies();
    replies.attach("a");
    replies.begin("a", reply("m1"));
    replies.clear("a");
    expect(replies.store.getState().replies).toEqual({});
    const before = replies.store.getState();
    replies.clear("a");
    expect(replies.store.getState()).toBe(before);
  });

  it("forgets the oldest reply past its bound", () => {
    const replies = createComposerReplies(3);
    for (const key of ["a", "b", "c", "d"]) {
      replies.attach(key);
      replies.begin(key, reply(`m-${key}`));
    }
    expect(Object.keys(replies.store.getState().replies)).toEqual(["b", "c", "d"]);
    // Answering again in an old conversation makes it the newest.
    replies.begin("b", reply("m-b2"));
    replies.begin("a", reply("m-a2"));
    expect(Object.keys(replies.store.getState().replies)).toEqual(["d", "b", "a"]);
  });

  it("counts the composers of a conversation, so one unmounting does not end the other's replies", () => {
    const replies = createComposerReplies();
    const first = replies.attach("a");
    const second = replies.attach("a");
    first();
    first();
    expect(replies.begin("a", reply("m1"))).toBe(true);
    second();
    expect(replies.begin("a", reply("m2"))).toBe(false);
    expect(replies.store.getState().taking).toEqual({});
  });
});

it("drops the replies of every conversation under a prefix and no other", () => {
  const replies = createComposerReplies();
  for (const key of ["room:general", "room:random", "roomy:general"]) {
    replies.attach(key);
    replies.begin(key, reply(key));
  }
  replies.clearUnder("room:");
  expect(Object.keys(replies.store.getState().replies)).toEqual(["roomy:general"]);
});
