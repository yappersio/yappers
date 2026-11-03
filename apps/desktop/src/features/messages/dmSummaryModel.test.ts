import { describe, expect, it } from "vitest";
import type { ConversationPageResponse } from "../../bridge/backend";
import { freshChatPreferences, orderedChats, type ChatRow } from "../groups/chatModel";
import { acceptDmSummary, unreadDmSummaries, DM_PREVIEW_CHARACTERS, type DmSummary } from "./dmSummaryModel";
import { SummaryFreshness } from "./dmSummaryRefresh";

function page(peer: string, at: number, revision = 1): ConversationPageResponse {
  return { revision, nextBeforeSeq: null, readThroughSeq: null, readThroughCreatedAtMs: null,
    messages: [{ direction: "incoming", peerAccountId: peer, deliveryId: peer, packetId: peer,
      createdAtMs: at, admittedAtMs: at, archiveSeq: "1", pageCursor: "1", text: `Hello ${peer}`,
      replyTo: null, attachments: [] }] };
}

describe("compact conversation summaries", () => {
  it("keeps the newest unread conversation and every ordering record across 3,000 peers", () => {
    let entries: Readonly<Record<string, DmSummary>> = {};
    const freshness = new SummaryFreshness();
    for (let index = 0; index < 3_000; index++) {
      const peer = `peer-${index}`;
      entries = acceptDmSummary(entries, peer, page(peer, index === 0 ? 9_000 : index));
      freshness.finish(peer, freshness.begin());
    }
    expect(Object.keys(entries)).toHaveLength(3_000);
    const rows = Object.values(entries).map<ChatRow>(summary => ({ key: `dm:${summary.peerAccountId}`,
      name: summary.peerAccountId, preview: summary.preview, updatedAt: summary.updatedAt,
      unread: summary.unread, partial: summary.unreadPartial }));
    expect(orderedChats(rows, freshChatPreferences(), "", "en", false)[0]).toMatchObject({
      key: "dm:peer-0", preview: "Hello peer-0", unread: 1, partial: false, updatedAt: 9_000,
    });
    freshness.markAll();
    expect(Object.keys(entries).every(peer => !freshness.isCurrent(peer))).toBe(true);
    const refreshed = acceptDmSummary(entries, "peer-0", { ...page("peer-0", 9_000, 2), readThroughSeq: "1" });
    expect(refreshed["peer-0"]?.unread).toBe(0);
    expect(Object.keys(refreshed)).toHaveLength(3_000);
    expect(refreshed["peer-0"]).not.toHaveProperty("messages");
  });

  it("ignores stale pages and preserves other peers on refresh", () => {
    let entries = acceptDmSummary({}, "a", page("a", 500, 2));
    entries = acceptDmSummary(entries, "b", page("b", 100));
    expect(acceptDmSummary(entries, "a", page("a", 1, 1))).toBe(entries);
    expect(acceptDmSummary(entries, "a", page("a", 1, 2))).toBe(entries);
    expect(acceptDmSummary(entries, "a", page("a", 600, 3))["b"]).toBe(entries["b"]);
  });
});

it("bounds stored previews without splitting Unicode or changing a message", () => {
  const original = page("a", 1); original.messages[0]!.text = "\u{1f642}".repeat(1000);
  const preview = acceptDmSummary({}, "a", original)["a"]!.preview!;
  expect(Array.from(preview)).toHaveLength(DM_PREVIEW_CHARACTERS);
  expect(preview.endsWith("\u2026")).toBe(true);
  expect(preview).not.toContain("\ufffd");
  expect(original.messages[0]!.text).toHaveLength(2000);
});

it("badges retain unread metadata without retaining any messages and honour both read marks", () => {
  let entries = acceptDmSummary({}, "a", page("a", 500));
  entries = acceptDmSummary(entries, "b", page("b", 600));
  expect(unreadDmSummaries(entries)).toBe(2);
  expect(entries.a).not.toHaveProperty("messages");
  entries = acceptDmSummary(entries, "a", { ...page("a", 500, 2), readThroughSeq: "1" });
  entries = acceptDmSummary(entries, "b", { ...page("b", 600, 2), readThroughCreatedAtMs: 600 });
  expect(unreadDmSummaries(entries)).toBe(0);
});
