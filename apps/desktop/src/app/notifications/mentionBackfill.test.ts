import { expect, it } from "vitest";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedChannelSummary } from "../../bridge/scopedSpacesBridge";
import { backfillCandidates, backfillMentions } from "./mentionBackfill";
import { channelMessageCursor } from "./inboxModel";
const message = (i: number, extra = {}) =>
  ({
    messageId: String(i),
    createOperationId: i.toString(16).padStart(64, "0"),
    createdAtMs: i,
    authorAccountId: "aiko",
    content: { kind: "available", text: "@Deniz hello" },
    reactions: [],
    ...extra,
  }) as unknown as ScopedMessage;
it("only unread text channels qualify, including role/everyone candidates", () => {
  const channels = [
    { channelType: "text", unreadCount: 0 },
    { channelType: "text", unreadCount: 3 },
    { channelType: "voice", unreadCount: 4 },
  ] as ScopedChannelSummary[];
  expect(backfillCandidates(channels)).toEqual([channels[1]]);
});
it("recovers old unread mentions/replies/roles, bounds twenty and excludes own/blocked/read rows", () => {
  const input = {
    page: Array.from({ length: 40 }, (_, i) => message(i + 1)),
    account: "me",
    names: ["Deniz"],
    blocked: new Set<string>(),
    cursor: null,
    space: "s",
    channel: "c",
    context: "general",
    now: 9_000_000,
    startedAt: 8_999_000,
  };
  expect(backfillMentions(input)).toHaveLength(20);
  const rows = [
    message(1),
    message(2, { authorAccountId: "me" }),
    message(3, { blockedAuthor: true }),
    message(4, { roleMention: true }),
    message(5, { replyTo: { mentionsReader: true } }),
    message(6, { newcomer: true }),
  ];
  const events = backfillMentions({
    ...input,
    page: rows,
    cursor: channelMessageCursor({ createdAt: 1, message: rows[0].createOperationId }),
  });
  expect(events.map((event) => event.kind)).toEqual(["roleMention", "reply"]);
  expect(events.every((event) => event.at === input.now && !event.context.includes("hello"))).toBe(
    true,
  );
});

it("never quietly claims a live message; pre-run and outside-window messages still qualify", () => {
  const events = backfillMentions({
    page: [message(999), message(1000), message(1001)],
    account: "me",
    names: ["Deniz"],
    blocked: new Set(),
    cursor: null,
    space: "s",
    channel: "c",
    context: "general",
    now: 1002,
    startedAt: 1000,
  });
  expect(events.map((event) => event.source.type === "channel" && event.source.createdAt)).toEqual([
    999,
  ]);
  expect(
    backfillMentions({
      page: [message(1001)],
      account: "me",
      names: ["Deniz"],
      blocked: new Set(),
      cursor: null,
      space: "s",
      channel: "c",
      context: "",
      now: 1_000_000,
      startedAt: 1000,
    }),
  ).toHaveLength(1);
});
