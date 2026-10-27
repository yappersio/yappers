import { describe, expect, it } from "vitest";

import {
  MAX_SEEN_MESSAGES,
  RECENT_MESSAGE_MS,
  detectNewChannelMessages,
  type ChannelSeen,
} from "./channelMessages";
import { ALICE, BOB, ME, scopedMessage } from "./notificationFixtures";

const NOW = 5_000_000;
const none: ReadonlySet<string> = new Set();

function detect(page: ReturnType<typeof scopedMessage>[], seen?: ChannelSeen, blocked = none, now = NOW) {
  return detectNewChannelMessages({ seen, page, localAccountId: ME, blockedAuthors: blocked, nowMs: now });
}

function recent(overrides: Parameters<typeof scopedMessage>[0] = {}) {
  return scopedMessage({ createdAtMs: NOW - 1_000, ...overrides });
}

describe("the first time a channel is seen", () => {
  it("reads through the exact own sibling-device create, keeping a later foreign mention news", () => {
    const older=recent({createdAtMs:NOW-3000,text:"before"});
    const mine=recent({createdAtMs:NOW-2000,authorAccountId:ME,authorDeviceId:BOB,text:"@me own mention"});
    const future=recent({createdAtMs:NOW-1000,text:"@me after"});
    expect(detect([future,mine,older],{ids:new Set()}).fresh).toEqual([future]);
  });
  it("an existing own reaction reads only through its exact target, never a foreign future cursor", () => {
    const target=recent({createdAtMs:NOW-2000,reactions:[{emoji:"ok",count:1,reactedByMe:true}]});
    const future=recent({createdAtMs:NOW-1000,text:"after target"});
    expect(detect([target]).fresh).toEqual([]);
    expect(detect([future,target],{ids:new Set()}).fresh).toEqual([future]);
  });
  it("pending/deleted or blocked own-interaction targets cannot grant a read-through prefix", () => {
    const older=recent({createdAtMs:NOW-3000});
    const deleted=recent({createdAtMs:NOW-2000,content:{kind:"deleted"},authorAccountId:ME});
    expect(detect([deleted,older],{ids:new Set()}).fresh).toEqual([older]);
    const blocked=recent({createdAtMs:NOW-2000,authorAccountId:BOB,reactions:[{emoji:"ok",count:1,reactedByMe:true}]});
    expect(detect([blocked,older],{ids:new Set()},new Set([BOB])).fresh).toEqual([older]);
  });
  it("takes only the newest message, the one the event most likely came from", () => {
    const newest = recent({ text: "newest" });
    const older = recent({ text: "older" });
    const result = detect([newest, older]);
    expect(result.fresh).toEqual([newest]);
  });

  it("takes nothing when the newest message is the reader's own", () => {
    const mine = recent({ authorAccountId: ME });
    const alices = recent({ authorAccountId: ALICE });
    expect(detect([mine, alices]).fresh).toEqual([]);
  });

  it("flags late-synced foreign history once the channel was seen, never own or blocked", () => {
    const old = scopedMessage({ createdAtMs: NOW - RECENT_MESSAGE_MS - 1, text: "@me offline" });
    const seenBefore: ChannelSeen = { ids: new Set() };
    expect(detect([old]).late).toBe(false);
    expect(detect([old], seenBefore)).toMatchObject({ fresh: [], late: true });
    expect(detect([old], { ids: new Set([old.messageId]) }).late).toBe(false);
    expect(detect([scopedMessage({ ...old, authorAccountId: ME })], seenBefore).late).toBe(false);
    expect(detect([old], seenBefore, new Set([old.authorAccountId])).late).toBe(false);
    expect(detect([recent()], seenBefore).late).toBe(false);
  });

  it("takes nothing when the newest message is old: history that only just synced", () => {
    const old = scopedMessage({ createdAtMs: NOW - RECENT_MESSAGE_MS - 1 });
    expect(detect([old]).fresh).toEqual([]);
    const justInside = scopedMessage({ createdAtMs: NOW - RECENT_MESSAGE_MS });
    expect(detect([justInside]).fresh).toEqual([justInside]);
  });

  it("remembers every settled message it looked at", () => {
    const page = [recent(), recent(), recent({ authorAccountId: ME })];
    const { seen } = detect(page);
    expect([...seen.ids]).toEqual(page.map((message) => message.messageId).reverse());
  });

  it("takes nothing from an empty page", () => {
    const result = detect([]);
    expect(result.fresh).toEqual([]);
    expect(result.seen.ids.size).toBe(0);
  });
});

describe("a channel seen before", () => {
  it("takes the messages it has not seen, newest first", () => {
    const first = recent({ text: "first" });
    const { seen } = detect([first]);
    const second = recent({ text: "second" });
    const third = recent({ authorAccountId: BOB, text: "third" });
    const result = detect([third, second, first], seen);
    expect(result.fresh).toEqual([third, second]);
  });

  it("takes a reply that arrives after an own message it looked at, though its clock runs behind", () => {
    const mine = recent({ createdAtMs: NOW - 1_000, authorAccountId: ME });
    const { seen } = detect([mine]);
    // The author's clock is two seconds behind: the reply sorts before the reader's message.
    const reply = recent({ createdAtMs: NOW - 3_000, text: "reply" });
    expect(detect([mine, reply], seen).fresh).toEqual([reply]);
  });

  it("takes a message once: the same page again is nothing new", () => {
    const first = recent();
    const { seen } = detect([first]);
    const second = recent();
    const once = detect([second, first], seen);
    expect(once.fresh).toEqual([second]);
    expect(detect([second, first], once.seen).fresh).toEqual([]);
  });

  it("does not take an edit or a reaction: the message id is the same", () => {
    const message = recent({ text: "before" });
    const { seen } = detect([message]);
    const edited = { ...message, edited: true, content: { kind: "available" as const, text: "after", attachments: [] } };
    const reacted = { ...message, reactions: [{ emoji: "x", count: 1, reactedByMe: false }] };
    expect(detect([edited], seen).fresh).toEqual([]);
    expect(detect([reacted], seen).fresh).toEqual([]);
  });

  it("leaves out the reader's own messages, from this device or another one", () => {
    const { seen } = detect([recent()]);
    const own = recent({ authorAccountId: ME, authorDeviceId: "phone" });
    const result = detect([own], seen);
    expect(result.fresh).toEqual([]);
    expect(result.seen.ids.has(own.messageId)).toBe(true);
  });

  it("leaves out blocked authors", () => {
    const { seen } = detect([recent()]);
    const blockedMessage = recent({ authorAccountId: BOB });
    const fine = recent({ authorAccountId: ALICE });
    expect(detect([blockedMessage, fine], seen, new Set([BOB])).fresh).toEqual([fine]);
  });

  it("leaves out deleted, malformed and old messages", () => {
    const { seen } = detect([recent()]);
    const deleted = recent({ content: { kind: "deleted" } });
    const malformed = recent({ content: { kind: "malformed" } });
    const old = scopedMessage({ createdAtMs: NOW - RECENT_MESSAGE_MS - 5_000 });
    const result = detect([deleted, malformed, old], seen);
    expect(result.fresh).toEqual([]);
    expect(result.seen.ids.has(deleted.messageId)).toBe(true);
    expect(result.seen.ids.has(old.messageId)).toBe(true);
  });

  it("tells a message whose content is still on its way once the content arrives", () => {
    const { seen } = detect([recent()]);
    const pendingKey = recent({ content: { kind: "keyPending" } });
    const pendingContent = recent({ content: { kind: "contentPending" } });
    const waiting = detect([pendingKey, pendingContent], seen);
    expect(waiting.fresh).toEqual([]);
    expect(waiting.seen.ids.has(pendingKey.messageId)).toBe(false);
    expect(waiting.seen.ids.has(pendingContent.messageId)).toBe(false);
    const arrived = { ...pendingContent, content: { kind: "available" as const, text: "here", attachments: [] } };
    expect(detect([arrived, pendingKey], waiting.seen).fresh).toEqual([arrived]);
  });

  it("takes an attachment-only message", () => {
    const { seen } = detect([recent()]);
    const attachment = recent({ text: null });
    expect(detect([attachment], seen).fresh).toEqual([attachment]);
  });

  it("forgets the oldest ids past the bound", () => {
    const many = Array.from({ length: MAX_SEEN_MESSAGES + 20 }, () => recent());
    let seen: ChannelSeen = { ids: new Set() };
    for (let start = 0; start < many.length; start += 10) {
      seen = detect(many.slice(start, start + 10).reverse(), seen).seen;
    }
    expect(seen.ids.size).toBe(MAX_SEEN_MESSAGES);
    expect(seen.ids.has(many[many.length - 1].messageId)).toBe(true);
    expect(seen.ids.has(many[0].messageId)).toBe(false);
  });
});
