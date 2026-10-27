import { describe, expect, it } from "vitest";
import {
  actionableInbox,
  channelMessageCursor,
  inboxTimeGroup,
  ingestInbox,
  inboxUnread,
  parseInboxItem,
  reconcileInbox,
  resolveInboxItem,
  trimInbox,
  INBOX_AGE_MS,
  type InboxEvent,
  type InboxItem,
  type InboxSource,
} from "./inboxModel";
import {
  DEFAULT_INBOX_PREFERENCES,
  INBOX_KINDS,
  inboxEventGates,
  inboxKindEnabled,
} from "./inboxRegistry";
const now = 1_800_000_000_000;
const event = (source: InboxSource, id = "event"): InboxEvent => ({
  id,
  kind: "friendRequest",
  at: now,
  actor: "Aiko",
  context: "",
  source,
  ext: {},
});
const item = (source: InboxSource): InboxItem => ({
  ...event(source),
  acknowledgedAt: null,
  outcome: null,
  count: 1,
  receipts: ["event"],
});
describe("notification source reconciliation", () => {
  it("resolves invites by DM read markers even before a Space card was rendered", () => {
    const invite = item({
      type: "invite",
      peer: "aiko",
      space: null,
      sequence: "42",
      createdAt: 100,
    });
    expect(
      resolveInboxItem(invite, {
        directRead: {
          aiko: { sequence: "41", createdAt: 99 },
        },
      }),
    ).toBeNull();
    expect(
      resolveInboxItem(invite, {
        directRead: {
          aiko: { sequence: "42", createdAt: 100 },
        },
      }),
    ).toBe("read");
  });
  it("uses exact backend cursors, including their operation tie-break, with their complete operation boundary", () => {
    const source = {
      type: "channel" as const,
      space: "s",
      channel: "c",
      message: "b".repeat(64),
      createdAt: 100,
    };
    const cursor = (operation: string) => "0000000000000064" + operation.repeat(64);
    expect(
      resolveInboxItem(item(source), {
        channelCursors: { "s/c": cursor("a") },
      }),
    ).toBeNull();
    expect(resolveInboxItem(item(source), { channelCursors: { "s/c": cursor("b") } })).toBe("read");
    expect(
      actionableInbox({
        ...item({ type: "buddy", peer: "a" }),
        kind: "buddyPicked",
        outcome: "dismissed",
      }),
    ).toBe(false);
  });
  const friend = item({ type: "friend", peer: "aiko", requestId: "request" });
  it("never treats unknown or loading source data as a resolved request", () => {
    expect(resolveInboxItem(friend, {})).toBeNull();
    expect(
      resolveInboxItem(friend, {
        contacts: { aiko: { state: "pending", canAccept: true, requestId: "request" } },
      }),
    ).toBeNull();
  });
  it("resolves accepted, declined, removed and replaced friend requests wherever handled", () => {
    expect(
      resolveInboxItem(friend, {
        contacts: { aiko: { state: "accepted", canAccept: false, requestId: null } },
      }),
    ).toBe("accepted");
    expect(
      resolveInboxItem(friend, {
        contacts: { aiko: { state: "ignored", canAccept: false, requestId: null } },
      }),
    ).toBe("declined");
    expect(resolveInboxItem(friend, { contacts: {} })).toBe("handled");
    expect(
      resolveInboxItem(friend, {
        contacts: { aiko: { state: "pending", canAccept: true, requestId: "replacement" } },
      }),
    ).toBe("handled");
  });
  it("uses individual join identities, not only counts; another admin can answer one", () => {
    const join = item({ type: "join", space: "tokyo", peer: "aiko", requestedAt: 12 });
    expect(resolveInboxItem(join, { joins: {} })).toBeNull();
    expect(resolveInboxItem(join, { joins: { tokyo: ["aiko:12"] } })).toBeNull();
    expect(resolveInboxItem(join, { joins: { tokyo: ["kenji:14"] } })).toBe("handled");
  });
  it("uses actual channel read marks and never the open route alone", () => {
    const message = item({
      type: "channel",
      space: "tokyo",
      channel: "general",
      message: "m1",
      createdAt: 100,
    });
    expect(resolveInboxItem(message, {})).toBeNull();
    expect(
      resolveInboxItem(message, {
        channelCursors: {
          "tokyo/general": channelMessageCursor({ createdAt: 99, message: "z".repeat(64) }),
        },
      }),
    ).toBeNull();
    expect(
      resolveInboxItem(message, {
        channelCursors: {
          "tokyo/general": channelMessageCursor({ createdAt: 100, message: "z".repeat(64) }),
        },
      }),
    ).toBe("read");
  });
  it("keeps own join verdicts until viewed, dismissed, or their Space is gone", () => {
    const declined = {
      ...item({ type: "ownJoin", space: "tokyo", requestedAt: 12, verdict: "declined" }),
      kind: "joinDeclined" as const,
    };
    expect(resolveInboxItem(declined, {})).toBeNull();
    expect(
      resolveInboxItem(declined, { ownJoins: { tokyo: { requestedAt: 12, status: "declined" } } }),
    ).toBeNull();
    expect(resolveInboxItem(declined, { ownJoins: {} })).toBe("handled");
    expect(resolveInboxItem(declined, { viewedSpaceList: true })).toBe("read");
    const approved = {
      ...declined,
      kind: "joinApproved" as const,
      source: { ...declined.source, verdict: "approved" } as InboxSource,
    };
    expect(resolveInboxItem(approved, {})).toBeNull();
    expect(resolveInboxItem(approved, { joinedSpaces: new Set(["tokyo"]) })).toBeNull();
    expect(resolveInboxItem(approved, { viewedSpace: "tokyo" })).toBe("read");
    expect(resolveInboxItem(approved, { joinedSpaces: new Set() })).toBe("gone");
    expect(parseInboxItem(approved)).toEqual(approved);
    expect(
      parseInboxItem({ ...approved, source: { ...approved.source, verdict: "invented" } }),
    ).toBeNull();
  });
  it("compares decimal archive sequences without losing precision and honors time marks", () => {
    const message = item({
      type: "direct",
      peer: "aiko",
      sequence: "18446744073709551615",
      createdAt: 100,
    });
    expect(
      resolveInboxItem(message, {
        directRead: { aiko: { sequence: "18446744073709551614", createdAt: 99 } },
      }),
    ).toBeNull();
    expect(
      resolveInboxItem(message, {
        directRead: { aiko: { sequence: "18446744073709551615", createdAt: null } },
      }),
    ).toBe("read");
    expect(
      resolveInboxItem(message, { directRead: { aiko: { sequence: "1", createdAt: 100 } } }),
    ).toBe("read");
  });
  it("resolves returned calls only after the missed call and for the same peer", () => {
    const call = item({ type: "call", peer: "aiko", callId: "c1", endedAt: 100 });
    expect(resolveInboxItem(call, { returnedCalls: { kenji: 200, aiko: 99 } })).toBeNull();
    expect(resolveInboxItem(call, { returnedCalls: { aiko: 101 } })).toBe("returned");
  });
  it("resolves buddy picks when added in Settings, and removes withdrawn picks", () => {
    const buddy = item({ type: "buddy", peer: "aiko" });
    expect(resolveInboxItem(buddy, {})).toBeNull();
    expect(
      resolveInboxItem(buddy, { buddies: { aiko: { trusted: false, trustsBack: true } } }),
    ).toBeNull();
    expect(
      resolveInboxItem(buddy, { buddies: { aiko: { trusted: true, trustsBack: true } } }),
    ).toBe("added");
    expect(resolveInboxItem(buddy, { buddies: {} })).toBe("gone");
  });
  it("resolves invitations once the Space is joined", () => {
    const invite = item({
      type: "invite",
      peer: "aiko",
      space: "tokyo",
      sequence: "42",
      createdAt: 100,
    });
    expect(resolveInboxItem(invite, { joinedSpaces: new Set() })).toBeNull();
    expect(resolveInboxItem(invite, { joinedSpaces: new Set(["tokyo"]) })).toBe("joined");
  });
  it("does not reorder rows or resurrect an outcome when sources change again", () => {
    const resolved = { ...friend, outcome: "accepted" as const };
    const other = { ...friend, id: "other" };
    expect(reconcileInbox([resolved, other], { contacts: {} })).toEqual([
      resolved,
      { ...other, outcome: "handled" },
    ]);
    expect(inboxUnread(resolved)).toBe(false);
    expect(actionableInbox({ ...friend, acknowledgedAt: now })).toBe(true);
  });
});
describe("bounded notification ingestion", () => {
  it("never persists DM excerpts or download names, including old documents", () => {
    for (const source of [
      { type: "direct", peer: "aiko", sequence: "4", createdAt: now },
      { type: "status", key: "file", route: "/settings/contribution" },
    ] as InboxSource[]) {
      const incoming = {
        ...event(source),
        kind: source.type === "direct" ? ("reply" as const) : ("downloadComplete" as const),
        context: "private contents.txt",
      };
      expect(ingestInbox([], incoming, now)[0].context).toBe("");
      expect(parseInboxItem({ ...item(source), ...incoming })?.context).toBe("");
    }
  });
  it("uses receipt time for peer clocks ahead or delayed beyond retention", () => {
    const incoming = event({
      type: "channel",
      space: "s",
      channel: "c",
      message: "m",
      createdAt: now + 120_000,
    });
    for (const at of [now + 120_000, now - INBOX_AGE_MS - 1]) {
      const received = ingestInbox([], { ...incoming, at }, now)[0];
      expect(received.at).toBe(now);
      expect(received.source).toEqual(incoming.source);
    }
  });
  it("bounds each coalesced receipt list to twenty", () => {
    let rows: InboxItem[] = [];
    for (let i = 0; i < 45; i++)
      rows = ingestInbox(
        rows,
        {
          ...event(
            { type: "channel", space: "s", channel: "c", message: String(i), createdAt: now },
            String(i),
          ),
          kind: "mention",
        },
        now,
      );
    expect(rows.every((row) => row.receipts.length <= 20)).toBe(true);
    expect(rows.reduce((n, row) => n + row.count, 0)).toBe(45);
  });
  it("deduplicates stable receipts across restarts and coalesces only the same conversation", () => {
    const first = {
      ...event(
        { type: "channel", space: "tokyo", channel: "general", message: "m1", createdAt: now },
        "m1",
      ),
      kind: "mention" as const,
    };
    const second = {
      ...first,
      id: "m2",
      source: { ...first.source, message: "m2" } as InboxSource,
    };
    const rows = ingestInbox(ingestInbox([], first, now), second, now);
    expect(rows).toHaveLength(1);
    expect(rows[0].count).toBe(2);
    expect(
      ingestInbox(
        rows.map((row) => parseInboxItem(JSON.parse(JSON.stringify(row)))!),
        second,
        now,
      ),
    ).toEqual(rows);
    expect(
      ingestInbox(
        rows,
        {
          ...second,
          id: "m3",
          source: {
            type: "channel",
            space: "other",
            channel: "general",
            message: "m3",
            createdAt: now,
          },
        },
        now,
      ),
    ).toHaveLength(2);
  });
  it("bounds age and count without keeping future or malformed dates", () => {
    const source: InboxSource = { type: "buddy", peer: "aiko" };
    const rows = Array.from({ length: 600 }, (_, i) => ({
      ...item(source),
      id: String(i),
      at: now - i,
    }));
    expect(trimInbox(rows, now)).toHaveLength(500);
    expect(
      trimInbox(
        [
          { ...rows[0], at: now - INBOX_AGE_MS - 1 },
          { ...rows[0], at: now + 300_001 },
        ],
        now,
      ),
    ).toEqual([]);
  });
  it("a late older channel message cannot move a burst's read boundary backwards", () => {
    const newer = {
      ...event(
        { type: "channel", space: "tokyo", channel: "general", message: "new", createdAt: 200 },
        "new",
      ),
      kind: "mention" as const,
    };
    const older = {
      ...newer,
      id: "old",
      at: now - 1000,
      source: { ...newer.source, message: "old", createdAt: 100 } as InboxSource,
    };
    const burst = ingestInbox(ingestInbox([], newer, now), older, now)[0];
    expect(burst.at).toBe(now);
    expect(
      resolveInboxItem(burst, {
        channelCursors: {
          "tokyo/general": channelMessageCursor({ createdAt: 150, message: "z".repeat(64) }),
        },
      }),
    ).toBeNull();
    expect(
      resolveInboxItem(burst, {
        channelCursors: {
          "tokyo/general": channelMessageCursor({ createdAt: 200, message: "z".repeat(64) }),
        },
      }),
    ).toBe("read");
  });
  it("direct bursts retain incomparable sequence/time read boundaries", () => {
    const first = {
      ...event({ type: "direct", peer: "aiko", sequence: "10", createdAt: 200 }, "d1"),
      kind: "reply" as const,
    };
    const second = {
      ...first,
      id: "d2",
      source: { type: "direct" as const, peer: "aiko", sequence: "20", createdAt: 100 },
    };
    const burst = ingestInbox(ingestInbox([], first, now), second, now)[0];
    expect(burst.readSources).toHaveLength(2);
    expect(
      resolveInboxItem(burst, { directRead: { aiko: { sequence: "5", createdAt: 150 } } }),
    ).toBeNull();
    expect(
      resolveInboxItem(burst, { directRead: { aiko: { sequence: "15", createdAt: 150 } } }),
    ).toBe("read");
    expect(parseInboxItem(JSON.parse(JSON.stringify(burst)))).toEqual(burst);
    expect(
      resolveInboxItem(burst, { directRead: { aiko: { sequence: "20", createdAt: null } } }),
    ).toBe("read");
  });
  it("a dominating direct boundary remains the source even with equal archive sequences", () => {
    const first = {
      ...event({ type: "direct", peer: "aiko", sequence: "10", createdAt: 200 }, "d1"),
      kind: "reply" as const,
    };
    const second = {
      ...first,
      id: "d2",
      source: { type: "direct" as const, peer: "aiko", sequence: "10", createdAt: 100 },
    };
    const burst = ingestInbox(ingestInbox([], first, now), second, now)[0];
    expect(burst.readSources).toBeUndefined();
    expect(
      resolveInboxItem(burst, { directRead: { aiko: { sequence: null, createdAt: 150 } } }),
    ).toBeNull();
  });
  it("isolates bad items and rejects untrusted navigation data", () => {
    const valid = {
      ...item({ type: "status", key: "update:1", route: "/settings/about" }),
      kind: "updateAvailable" as const,
    };
    expect(parseInboxItem(valid)).toEqual(valid);
    expect(parseInboxItem({ ...valid, kind: "unregistered" })).toBeNull();
    expect(
      parseInboxItem({
        ...valid,
        source: { type: "status", key: "x", route: "https://example.invalid/" },
      }),
    ).toBeNull();
    expect(parseInboxItem({ ...valid, count: -1 })).toBeNull();
    expect(parseInboxItem({ ...valid, kind: "friendRequest" })).toBeNull();
    expect([valid, null, { bad: true }].map(parseInboxItem).filter(Boolean)).toEqual([valid]);
  });
  it("keeps Security always on and opt-in kinds quiet by default", () => {
    const disabled = {
      ...DEFAULT_INBOX_PREFERENCES,
      categories: Object.fromEntries(
        Object.keys(DEFAULT_INBOX_PREFERENCES.categories).map((key) => [key, false]),
      ) as typeof DEFAULT_INBOX_PREFERENCES.categories,
    };
    for (const kind of Object.keys(INBOX_KINDS) as (keyof typeof INBOX_KINDS)[]) {
      expect(inboxKindEnabled(kind, disabled)).toBe(INBOX_KINDS[kind].category === "security");
    }
    expect(inboxKindEnabled("reaction", DEFAULT_INBOX_PREFERENCES)).toBe(false);
    expect(inboxKindEnabled("voiceActivity", DEFAULT_INBOX_PREFERENCES)).toBe(false);
    expect(inboxKindEnabled("reaction", { ...DEFAULT_INBOX_PREFERENCES, reactions: true })).toBe(
      true,
    );
    const native = inboxEventGates({
      ...DEFAULT_INBOX_PREFERENCES,
      categories: { ...DEFAULT_INBOX_PREFERENCES.categories, messages: false },
    });
    expect(native.directMessage).toBe(false);
    expect(native.mention).toBe(false);
    expect(native.spaceInvite).toBe(true);
    expect(native.deviceAdded).toBe(true);
  });
});

it("historical catch-up retains the actual date without allowing a future time", () => {
  const now = Date.now(),
    old = now - 3 * 86400_000;
  const event: InboxEvent = {
    id: "backfill-old",
    kind: "mention",
    at: now,
    actor: "Aiko",
    context: "general",
    source: { type: "channel", space: "s", channel: "c", message: "m", createdAt: old },
    backfilled: true,
    ext: {},
  };
  const row = ingestInbox([], event, now)[0];
  expect(row.at).toBe(old);
  expect(inboxTimeGroup(row.at, now)).toBe("earlier");
  expect(row).not.toHaveProperty("backfilled");
  expect(
    ingestInbox(
      [],
      {
        ...event,
        source: {
          ...(event.source as Extract<InboxSource, { type: "channel" }>),
          createdAt: now + 1000,
        },
      },
      now,
    )[0].at,
  ).toBe(now);
});
