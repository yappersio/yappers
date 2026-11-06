import { expect, it } from "vitest";
import type { ScopedQueryEntry } from "../../features/scopedSpaces/scopedSpaceQueryStore";
import { SCOPED_SPACE_LIST_KEY, scopedChannelsKey } from "../../features/scopedSpaces/scopedSpaceQueryRuntime";
import { conversationKey } from "../../features/messages/conversationStore";
import { inboxContextKeys, inboxContexts, pickEntries } from "./inboxContext";
import type { InboxItem } from "./inboxModel";
import { ALICE, ME, SPACE, GENERAL, directMessage, channelSummary } from "./notificationFixtures";

const item = (id: string, source: InboxItem["source"]): InboxItem => ({
  id, kind: "mention", source, at: 1, actor: "Aiko", context: "Stored context",
  acknowledgedAt: null, outcome: null, count: 1, receipts: [id], ext: {},
});

it("uses direct query keys and indexes each relevant channel list once", () => {
  const key = scopedChannelsKey(SPACE);
  const channelEntry: ScopedQueryEntry = {
    kind: "channels", spaceId: SPACE, channels: [channelSummary({ name: "general" })],
    categories: [], status: "ready", requestGeneration: 1, errorCode: null,
  };
  let channelReads = 0;
  const entries = new Proxy({ [key]: channelEntry }, {
    ownKeys() { throw new Error("must not scan query entries"); },
    get(target, property) {
      if (property === key) channelReads++;
      return Reflect.get(target, property);
    },
  });
  const source: InboxItem["source"] = {
    type: "channel", space: SPACE, channel: GENERAL, message: "m", createdAt: 1,
  };
  const contexts = inboxContexts([item("one", source), item("two", source)], entries, {}, ME, true);
  expect(contexts.get("one")).toBe("#general");
  expect(contexts.get("two")).toBe("#general");
  expect(channelReads).toBe(1);
});

it("looks up direct excerpts by delivery/sequence and obeys content privacy", () => {
  const row = item("direct", {
    type: "direct", peer: ALICE, sequence: "7", delivery: "delivery", createdAt: 1,
  });
  const conversations = {
    [conversationKey(ME, ALICE)]: {
      messages: [directMessage({ archiveSeq: "7", deliveryId: "delivery", text: "Live text" })],
    },
  };
  expect(inboxContexts([row], {}, conversations, ME, true).get(row.id)).toBe("Live text");
  expect(inboxContexts([row], {}, conversations, ME, false).get(row.id)).toBe("");
  expect(inboxContexts([row], {}, conversations, "other-account", true).get(row.id)).toBe("");
});

it("retains real stored context while queries are loading", () => {
  const row = item("join", { type: "join", peer: ALICE, space: SPACE, requestedAt: 1 });
  expect(inboxContexts([row], {}, {}, ME, true).get(row.id)).toBe("Stored context");
});

it("reads only the requested DM message instead of indexing all loaded text", () => {
  const row = item("direct", {
    type: "direct", peer: ALICE, sequence: "7", createdAt: 1,
  });
  const unrelated = directMessage({ archiveSeq: "8" });
  Object.defineProperty(unrelated, "text", {
    get() { throw new Error("unrelated text must not be indexed"); },
  });
  const conversations = {
    [conversationKey(ME, ALICE)]: {
      messages: [directMessage({ archiveSeq: "7", text: "Requested" }), unrelated],
    },
  };
  expect(inboxContexts([row], {}, conversations, ME, true).get(row.id)).toBe("Requested");
});

it("names the entries the contexts read, and picks only those", () => {
  const channel = item("channel", { type: "channel", space: SPACE, channel: GENERAL, message: "m", createdAt: 1 });
  const direct = item("direct", { type: "direct", peer: ALICE, sequence: "7", createdAt: 1 });
  const join = item("join", { type: "join", peer: ALICE, space: SPACE, requestedAt: 1 });
  const keys = inboxContextKeys([channel, direct, join, channel], ME);
  expect(keys.queries).toEqual([SCOPED_SPACE_LIST_KEY, scopedChannelsKey(SPACE)]);
  expect(keys.conversations).toEqual([conversationKey(ME, ALICE)]);
  expect(pickEntries({ a: 1, b: 2, c: 3 }, ["c", "a", "missing"])).toEqual({ c: 3, a: 1 });
});
