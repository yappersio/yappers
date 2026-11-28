import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";

import {
  groupScopedMessages,
  reuseScopedGroups,
  scopedAttachmentCardState,
  scopedAuthor,
  scopedBlockedAuthors,
  scopedBlockedRunShown,
  scopedMemberNames,
  scopedDayDetail,
  scopedDayDetailFormat,
  scopedDayFormat,
  scopedDayLabel,
  scopedDeliveryTick,
  scopedExcerpt,
  scopedGroupKeyOf,
  scopedKeyPendingRunStarts,
  scopedLastEditable,
  scopedMessageMutable,
  scopedMemberIndex,
  scopedNewDividerId,
  scopedRoleLabel,
  scopedTimeFormat,
  withRevealed,
  type ScopedAuthorNaming,
} from "./scopedTimelineAdapter";

const LOCAL = "c".repeat(64);
const PEER = "d".repeat(64);
const MINUTE = 60_000;
const BASE = new Date(2026, 8, 25, 12, 0).getTime();

function message(id: string, author: string, atMs: number, overrides: Partial<ScopedMessage> = {}): ScopedMessage {
  return {
    messageId: id,
    createOperationId: `op-${id}`,
    authorAccountId: author,
    authorDeviceId: "e".repeat(64),
    createdAtMs: atMs,
    edited: false,
    content: { kind: "available", text: `text ${id}`, attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
    ...overrides,
  };
}

const NONE_BLOCKED: ReadonlySet<string> = new Set();

function contact(accountId: string, state: ContactSnapshot["state"]): ContactSnapshot {
  return {
    accountId,
    state,
    requestId: null,
    profile: null,
    canAccept: false,
    canIgnore: false,
    canBlock: state !== "blocked",
  };
}

function ids(groups: ReturnType<typeof groupScopedMessages>): string[][] {
  return groups.map((group) => group.messages.map((entry) => entry.messageId));
}

describe("groupScopedMessages", () => {
  it("turns the store's newest-first order into reading order, grouped by author within five minutes", () => {
    const newestFirst = [
      message("m4", PEER, BASE + 12 * MINUTE),
      message("m3", LOCAL, BASE + 3 * MINUTE),
      message("m2", PEER, BASE + MINUTE),
      message("m1", PEER, BASE),
    ];
    const groups = groupScopedMessages(newestFirst, null, NONE_BLOCKED);
    expect(ids(groups)).toEqual([["m1", "m2"], ["m3"], ["m4"]]);
    expect(groups[0].key).toBe("m1");
  });

  it("opens a group of its own at the New messages divider", () => {
    const newestFirst = [message("m2", PEER, BASE + MINUTE), message("m1", PEER, BASE)];
    expect(ids(groupScopedMessages(newestFirst, "m2", NONE_BLOCKED))).toEqual([["m1"], ["m2"]]);
  });

  it("never groups across a calendar day", () => {
    const newestFirst = [message("m2", PEER, BASE + MINUTE), message("m1", PEER, BASE)];
    const dayOf = (timeMs: number) => (timeMs >= BASE + MINUTE ? "day-2" : "day-1");
    expect(ids(groupScopedMessages(newestFirst, null, NONE_BLOCKED, dayOf))).toEqual([["m1"], ["m2"]]);
  });
});

describe("scopedKeyPendingRunStarts", () => {
  const locked = (id: string, atMs: number) =>
    message(id, PEER, atMs, { content: { kind: "keyPending" } });

  it("marks the oldest message of one run, not the rest", () => {
    const newestFirst = [
      message("m4", PEER, BASE + 3 * MINUTE),
      locked("m3", BASE + 2 * MINUTE),
      locked("m2", BASE + MINUTE),
      locked("m1", BASE),
    ];
    expect([...scopedKeyPendingRunStarts(newestFirst)]).toEqual(["m1"]);
  });

  it("marks each run, split by an available or a deleted message", () => {
    const newestFirst = [
      locked("m6", BASE + 5 * MINUTE),
      message("m5", PEER, BASE + 4 * MINUTE),
      locked("m4", BASE + 3 * MINUTE),
      message("m3", PEER, BASE + 2 * MINUTE, { content: { kind: "deleted" } }),
      locked("m2", BASE + MINUTE),
      locked("m1", BASE),
    ];
    expect([...scopedKeyPendingRunStarts(newestFirst)]).toEqual(["m1", "m4", "m6"]);
  });

  it("marks a run that reaches the newest end on its oldest message", () => {
    const newestFirst = [
      locked("m3", BASE + 2 * MINUTE),
      locked("m2", BASE + MINUTE),
      message("m1", PEER, BASE),
    ];
    expect([...scopedKeyPendingRunStarts(newestFirst)]).toEqual(["m2"]);
    expect([...scopedKeyPendingRunStarts([locked("m2", BASE + MINUTE), locked("m1", BASE)])]).toEqual(["m1"]);
  });

  it("is empty for no messages", () => {
    expect(scopedKeyPendingRunStarts([]).size).toBe(0);
  });

  it("moves the run start to the next message when the first unlocks", () => {
    expect([...scopedKeyPendingRunStarts([
      locked("m3", BASE + 2 * MINUTE),
      locked("m2", BASE + MINUTE),
    ])]).toEqual(["m2"]);
    // m2 unlocked (now available): the run now starts at m3.
    expect([...scopedKeyPendingRunStarts([
      locked("m3", BASE + 2 * MINUTE),
      message("m2", PEER, BASE + MINUTE),
    ])]).toEqual(["m3"]);
  });

  it("moves the run start back when an older page adds a locked message before it", () => {
    const page = [locked("m2", BASE + MINUTE), locked("m1", BASE)];
    expect([...scopedKeyPendingRunStarts(page)]).toEqual(["m1"]);
    const withOlder = [locked("m2", BASE + MINUTE), locked("m1", BASE), locked("m0", BASE - MINUTE)];
    expect([...scopedKeyPendingRunStarts(withOlder)]).toEqual(["m0"]);
  });
});

describe("blocked authors' runs", () => {
  const BLOCKED = "f".repeat(64);
  const OTHER_BLOCKED = "9".repeat(64);
  const BLOCKING: ReadonlySet<string> = new Set([BLOCKED, OTHER_BLOCKED]);

  it("collapses consecutive blocked messages into one run, whoever wrote them and however far apart", () => {
    const newestFirst = [
      message("m5", PEER, BASE + 40 * MINUTE),
      message("m4", OTHER_BLOCKED, BASE + 30 * MINUTE),
      message("m3", BLOCKED, BASE + 20 * MINUTE),
      message("m2", BLOCKED, BASE + MINUTE),
      message("m1", PEER, BASE),
    ];
    const groups = groupScopedMessages(newestFirst, null, BLOCKING);
    expect(ids(groups)).toEqual([["m1"], ["m2", "m3", "m4"], ["m5"]]);
    expect(groups.map((group) => group.blocked === null)).toEqual([true, false, true]);
    const run = groups[1];
    expect(run.key).toBe("m2");
    expect(run.startedAtMs).toBe(BASE + MINUTE);
    // Once shown, the run's messages keep the usual author groups.
    expect(run.blocked?.map((group) => group.messages.map((entry) => entry.messageId))).toEqual([
      ["m2"],
      ["m3"],
      ["m4"],
    ]);
  });

  it("groups a single blocked message as a run of one", () => {
    const groups = groupScopedMessages([message("m1", BLOCKED, BASE)], null, BLOCKING);
    expect(ids(groups)).toEqual([["m1"]]);
    expect(groups[0].blocked).toHaveLength(1);
  });

  it("breaks a run at a calendar day and at the New messages divider", () => {
    const newestFirst = [
      message("m3", BLOCKED, BASE + 2 * MINUTE),
      message("m2", BLOCKED, BASE + MINUTE),
      message("m1", BLOCKED, BASE),
    ];
    const dayOf = (timeMs: number) => (timeMs >= BASE + 2 * MINUTE ? "day-2" : "day-1");
    expect(ids(groupScopedMessages(newestFirst, null, BLOCKING, dayOf))).toEqual([["m1", "m2"], ["m3"]]);
    expect(ids(groupScopedMessages(newestFirst, "m2", BLOCKING))).toEqual([["m1"], ["m2", "m3"]]);
  });

  it("follows the contacts, not a cached page's stale blockedAuthor flag", () => {
    // Read while Yuki was blocked, then unblocked: the cached flags still say blocked.
    const stale = [message("m2", BLOCKED, BASE + MINUTE, { blockedAuthor: true }), message("m1", PEER, BASE)];
    const afterUnblock = groupScopedMessages(stale, null, NONE_BLOCKED);
    expect(afterUnblock.every((group) => group.blocked === null)).toBe(true);
    // Read before a Block: no flag yet, but the contacts already say blocked.
    const fresh = [message("m2", BLOCKED, BASE + MINUTE), message("m1", PEER, BASE)];
    const afterBlock = groupScopedMessages(fresh, null, scopedBlockedAuthors([contact(BLOCKED, "blocked")]));
    expect(afterBlock.map((group) => group.blocked === null)).toEqual([true, false]);
  });

  it("lets an arrival join a shown run shown, and a collapsed run collapsed, under the same key", () => {
    const before = [message("m2", BLOCKED, BASE + MINUTE), message("m1", BLOCKED, BASE)];
    const after = [message("m3", OTHER_BLOCKED, BASE + 2 * MINUTE), ...before];
    const [openRun] = groupScopedMessages(before, null, BLOCKING);
    const [grown] = groupScopedMessages(after, null, BLOCKING);
    if (openRun === undefined || grown === undefined) throw new Error("no run");
    expect(grown.key).toBe(openRun.key);
    expect(grown.messages).toHaveLength(3);
    // The reader showed the run before the arrival: it stays shown, the new message with it.
    const shown = withRevealed(new Set(), ["m1", "m2"], true);
    expect(scopedBlockedRunShown(grown, shown)).toBe(true);
    // Never shown: it stays collapsed, its count grown.
    expect(scopedBlockedRunShown(grown, new Set())).toBe(false);
  });

  it("takes the blocked accounts from the contacts", () => {
    const contacts = [contact(PEER, "accepted"), contact(BLOCKED, "blocked"), contact(LOCAL, "pending")];
    expect([...scopedBlockedAuthors(contacts)]).toEqual([BLOCKED]);
  });

  it("shows a run once any of its messages is revealed", () => {
    const groups = groupScopedMessages(
      [message("m3", PEER, BASE + 2 * MINUTE), message("m2", BLOCKED, BASE + MINUTE), message("m1", BLOCKED, BASE)],
      null,
      BLOCKING,
    );
    const run = groups[0];
    expect(scopedBlockedRunShown(run, new Set())).toBe(false);
    expect(scopedBlockedRunShown(run, new Set(["m2"]))).toBe(true);
  });

  it("reveals and hides message ids, keeping the same set when nothing changes", () => {
    const none: ReadonlySet<string> = new Set();
    const shown = withRevealed(none, ["m1", "m2"], true);
    expect([...shown]).toEqual(["m1", "m2"]);
    expect(withRevealed(shown, ["m1"], true)).toBe(shown);
    expect([...withRevealed(shown, ["m1", "m2"], false)]).toEqual([]);
    expect(withRevealed(none, ["m1"], false)).toBe(none);
  });
});

describe("scopedNewDividerId", () => {
  const newestFirst = [
    message("m4", LOCAL, BASE + 4 * MINUTE),
    message("m3", PEER, BASE + 3 * MINUTE),
    message("m2", PEER, BASE + 2 * MINUTE),
    message("m1", PEER, BASE + MINUTE),
  ];

  it("sits above the oldest unread message from someone else", () => {
    expect(scopedNewDividerId(newestFirst, 3, LOCAL)).toBe("m2");
  });

  it("is nowhere when nothing is unread or only the reader's own sends are", () => {
    expect(scopedNewDividerId(newestFirst, 0, LOCAL)).toBeNull();
    expect(scopedNewDividerId(newestFirst, 1, LOCAL)).toBeNull();
  });
});

describe("scopedGroupKeyOf", () => {
  it("finds the group that holds a message, or null", () => {
    const groups = groupScopedMessages(
      [message("m2", PEER, BASE + MINUTE), message("m1", PEER, BASE)],
      null,
      NONE_BLOCKED,
    );
    expect(scopedGroupKeyOf(groups, "m2")).toBe("m1");
    expect(scopedGroupKeyOf(groups, "zz")).toBeNull();
    expect(scopedGroupKeyOf(groups, null)).toBeNull();
  });
});

describe("scopedAuthor", () => {
  function contact(accountId: string, state: ContactSnapshot["state"], displayName: string): ContactSnapshot {
    return {
      accountId,
      state,
      requestId: null,
      profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, automated: false, revision: null },
      canAccept: false,
      canIgnore: false,
      canBlock: false,
    };
  }

  const naming: ScopedAuthorNaming = {
    localAccountId: LOCAL,
    localName: "Ada",
    youLabel: "You",
    contacts: [contact(PEER, "accepted", "Grace"), contact("f".repeat(64), "pending", "Mallory")],
    memberNames: new Map(),
  };

  it("names the reader by their profile name, else You", () => {
    expect(scopedAuthor(LOCAL, naming)).toEqual({ name: "Ada", kind: "self" });
    expect(scopedAuthor(LOCAL, { ...naming, localName: "  " })).toEqual({ name: "You", kind: "self" });
  });

  it("names an accepted friend by their display name and anyone else by the id prefix", () => {
    expect(scopedAuthor(PEER, naming)).toEqual({ name: "Grace", kind: "contact" });
    // A pending request's self-chosen name is not trusted as a name.
    expect(scopedAuthor("f".repeat(64), naming)).toEqual({ name: "f".repeat(12), kind: "id" });
  });

  it("orders You, then the friend's name, then the member's own Space name, then the id prefix (S47)", () => {
    const STRANGER = "e".repeat(64);
    const memberNames = scopedMemberNames([
      { accountId: LOCAL, displayName: "Ada in the Space" },
      { accountId: PEER, displayName: "Grace H." },
      { accountId: STRANGER, displayName: "  Bora  " },
      { accountId: "f".repeat(64), displayName: null },
    ]);
    const spaced = { ...naming, memberNames };
    // The reader's own name wins over its Space card, and "You" stands in without one.
    expect(scopedAuthor(LOCAL, spaced)).toEqual({ name: "Ada", kind: "self" });
    expect(scopedAuthor(LOCAL, { ...spaced, localName: null })).toEqual({ name: "You", kind: "self" });
    // The name the reader knows a friend by wins over the friend's own Space name.
    expect(scopedAuthor(PEER, spaced)).toEqual({ name: "Grace", kind: "contact" });
    expect(scopedAuthor(STRANGER, spaced)).toEqual({ name: "Bora", kind: "member" });
    // A pending contact's name is not trusted; no card and no member entry (left) give the prefix.
    expect(scopedAuthor("f".repeat(64), spaced)).toEqual({ name: "f".repeat(12), kind: "id" });
    expect(scopedAuthor("9".repeat(64), spaced)).toEqual({ name: "9".repeat(12), kind: "id" });
  });

  it("keeps only real Space names, the first per account", () => {
    const names = scopedMemberNames([
      { accountId: "a", displayName: " " },
      { accountId: "b", displayName: "Bora" },
      { accountId: "b", displayName: "Other device" },
    ]);
    expect([...names]).toEqual([["b", "Bora"]]);
  });
});

describe("scopedRoleLabel", () => {
  const ADMIN = "a".repeat(64);
  const OWNER = "f".repeat(64);
  const labels = { owner: "Owner", admin: "Admin" };
  const roles: ScopedRoleSummary[] = [
    {
      roleId: "r1",
      name: "Mods",
      permissions: [],
      color: null,
      badge: null,
      hoist: false,
      memberCount: 1,
    },
    {
      roleId: "r2",
      name: "Crew",
      permissions: [],
      color: null,
      badge: null,
      hoist: false,
      memberCount: 1,
    },
  ];
  function member(accountId: string, overrides: Partial<ScopedSpaceMember> = {}): ScopedSpaceMember {
    return {
      accountId,
      displayName: null,
      isOwner: false,
      isLocal: false,
      membershipOperationId: "o".repeat(64),
      isAdmin: false,
      roleIds: [],
      hasAvatar: false,
      photoHash: null,
      profileRevision: null,
      automated: false,
      ...overrides,
    };
  }
  const members = scopedMemberIndex([
    member(PEER, { roleIds: ["r2", "r1"] }),
    member(ADMIN, { isAdmin: true, roleIds: ["r1"] }),
    member(OWNER, { isOwner: true }),
  ]);

  it("names the owner Owner and a system Admin Admin, before any role", () => {
    expect(scopedRoleLabel(OWNER, members, roles, OWNER, labels)).toBe("Owner");
    expect(scopedRoleLabel(ADMIN, members, roles, OWNER, labels)).toBe("Admin");
  });

  it("knows the owner from the Space summary before the members load", () => {
    expect(scopedRoleLabel(OWNER, null, null, OWNER, labels)).toBe("Owner");
  });

  it("shows the member's first role in the Space's role order", () => {
    expect(scopedRoleLabel(PEER, members, roles, OWNER, labels)).toBe("Mods");
  });

  it("guesses nothing while the members or roles are missing, or for a member without roles", () => {
    expect(scopedRoleLabel(PEER, null, roles, OWNER, labels)).toBeNull();
    expect(scopedRoleLabel(PEER, members, null, OWNER, labels)).toBeNull();
    expect(scopedRoleLabel(LOCAL, members, roles, OWNER, labels)).toBeNull();
  });
});

describe("message facts", () => {
  it("maps the attachment wire state onto the card", () => {
    expect(scopedAttachmentCardState("available")).toBe("available");
    expect(scopedAttachmentCardState("not_downloaded")).toBe("downloadable");
    expect(scopedAttachmentCardState("pending")).toBe("transferring");
    expect(scopedAttachmentCardState("invalid")).toBe("unavailable");
  });

  it("ticks only what the backend reports, never a read state", () => {
    expect(scopedDeliveryTick(message("m1", LOCAL, BASE, { delivery: "sent" }))).toBe("sent");
    expect(scopedDeliveryTick(message("m1", LOCAL, BASE, { delivery: "delivered" }))).toBe("delivered");
    expect(scopedDeliveryTick(message("m1", PEER, BASE))).toBeNull();
  });

  it("finds the reader's newest editable message for Up in an empty composer", () => {
    const newestFirst = [
      message("m3", PEER, BASE + 2 * MINUTE),
      message("m2", LOCAL, BASE + MINUTE, { content: { kind: "deleted" } }),
      message("m1", LOCAL, BASE),
    ];
    expect(scopedLastEditable(newestFirst, LOCAL)?.messageId).toBe("m1");
    expect(scopedLastEditable([newestFirst[0]], LOCAL)).toBeNull();
  });

  // Review M8: a GIF or sticker message offers no edit, by menu or by Up.
  it("never offers a GIF or sticker message for edit", () => {
    const gif = message("m3", LOCAL, BASE + 2 * MINUTE, {
      content: {
        kind: "available", text: null, attachments: [], gifInvalid: true, gif: null, sticker: null,
      },
    });
    const sticker = message("m2", LOCAL, BASE + MINUTE, {
      content: {
        kind: "available", text: null, attachments: [], gif: null, gifInvalid: false,
        sticker: { title: "", width: 64, height: 64, stickerId: "e".repeat(64), packItem: null, pack: null },
      },
    });
    const plain = message("m1", LOCAL, BASE);
    expect(scopedMessageMutable(gif, LOCAL)).toBe(false);
    expect(scopedMessageMutable(sticker, LOCAL)).toBe(false);
    expect(scopedLastEditable([gif, sticker, plain], LOCAL)?.messageId).toBe("m1");
  });

  it("folds whitespace in an excerpt and falls back to file names", () => {
    const spaced = message("m1", PEER, BASE, { content: { kind: "available", text: " a \n\n b ", attachments: [] } });
    expect(scopedExcerpt(spaced)).toBe("a b");
    const files = message("m2", PEER, BASE, {
      content: {
        kind: "available",
        text: null,
        attachments: [
          {
            originOperationId: "f".repeat(64),
            fileName: "notes.txt",
            mediaType: "text/plain",
            ciphertextBytes: 10,
            plaintextBytes: 8,
            state: "available",
          },
        ],
      },
    });
    expect(scopedExcerpt(files)).toBe("notes.txt");
    expect(scopedExcerpt(message("m3", PEER, BASE, { content: { kind: "keyPending" } }))).toBe("");
  });
});

describe("time labels", () => {
  const labels = { today: "Today", yesterday: "Yesterday" };

  it("says Today and Yesterday, else the weekday and date", () => {
    const format = scopedDayFormat("en");
    expect(scopedDayLabel(BASE, BASE + MINUTE, format, labels)).toBe("Today");
    expect(scopedDayLabel(BASE - 24 * 60 * MINUTE, BASE, format, labels)).toBe("Yesterday");
    expect(scopedDayLabel(BASE - 3 * 24 * 60 * MINUTE, BASE, format, labels)).toBe("Tuesday, September 22");
  });

  it("writes the date out beside Today and Yesterday only", () => {
    const format = scopedDayDetailFormat("en");
    expect(scopedDayDetail(BASE, BASE + MINUTE, format)).toBe("Fri 25 Sep");
    expect(scopedDayDetail(BASE - 3 * 24 * 60 * MINUTE, BASE, format)).toBeNull();
  });

  it("shows 24-hour times in every locale", () => {
    const evening = new Date(2026, 8, 25, 18, 2).getTime();
    expect(scopedTimeFormat("en").format(evening)).toBe("18:02");
    expect(scopedTimeFormat("tr").format(evening)).toBe("18:02");
  });
});


it("indexes each immutable member array once, including empty and duplicate names", () => {
  let reads = 0;
  const people = Array.from({ length: 5_000 }, (_, i) => ({
    accountId: String(i), get displayName() { reads++; return `Person ${i}`; },
  }));
  const names = scopedMemberNames(people);
  expect(reads).toBe(5_000);
  expect(scopedMemberNames(people)).toBe(names);
  expect(reads).toBe(5_000);
  expect([...scopedMemberNames([
    { accountId: "a", displayName: " " }, { accountId: "a", displayName: " New " },
    { accountId: "a", displayName: "Later" },
  ])]).toEqual([["a", "New"]]);
});

describe("reuseScopedGroups", () => {
  const m1 = message("m1", PEER, BASE);
  const m2 = message("m2", PEER, BASE + MINUTE);
  const m3 = message("m3", LOCAL, BASE + 3 * MINUTE);

  it("keeps every group object, and the list, when no message changed", () => {
    const first = groupScopedMessages([m3, m2, m1], null, NONE_BLOCKED);
    const again = groupScopedMessages([m3, m2, m1], null, NONE_BLOCKED);
    expect(reuseScopedGroups(first, again)).toBe(first);
  });

  it("keeps an unchanged older group when a new message arrives at the newest end", () => {
    const locked = (id: string, atMs: number) =>
      message(id, PEER, atMs, { content: { kind: "keyPending" } });
    const m2 = locked("m2", BASE + MINUTE);
    const m1 = locked("m1", BASE);
    const first = groupScopedMessages([m2, m1], null, NONE_BLOCKED);
    const m4 = message("m4", LOCAL, BASE + 20 * MINUTE);
    const next = reuseScopedGroups(first, groupScopedMessages([m4, m2, m1], null, NONE_BLOCKED));
    expect(next[0]).toBe(first[0]);
    expect([...(next[0].keyPendingStarts ?? [])]).toEqual(["m1"]);
    expect(next[1].messages[0]).toBe(m4);
  });

  it("re-renders exactly the groups whose run start an unlock moves", () => {
    const locked = (id: string, atMs: number) =>
      message(id, PEER, atMs, { content: { kind: "keyPending" } });
    const m5 = message("m5", LOCAL, BASE + 30 * MINUTE);
    const m3 = locked("m3", BASE + 3 * MINUTE);
    const m2 = locked("m2", BASE + 2 * MINUTE);
    const m1 = locked("m1", BASE + MINUTE);
    const m0 = locked("m0", BASE - 10 * MINUTE);
    const first = groupScopedMessages([m5, m3, m2, m1, m0], null, NONE_BLOCKED);
    expect(ids(first)).toEqual([["m0"], ["m1", "m2", "m3"], ["m5"]]);
    const next = reuseScopedGroups(first, groupScopedMessages([
      m5,
      m3,
      // m2 unlocked: the run now starts at m3, while m0 keeps its run.
      message("m2", PEER, BASE + 2 * MINUTE),
      m1,
      m0,
    ], null, NONE_BLOCKED));
    expect(next[0]).toBe(first[0]);
    expect(next[1]).not.toBe(first[1]);
    expect([...(next[1].keyPendingStarts ?? [])]).toEqual(["m3"]);
    expect(next[2]).toBe(first[2]);
  });

  it("re-renders an unchanged group when an earlier run start moves into it", () => {
    const locked = (id: string, atMs: number, author: string) =>
      message(id, author, atMs, { content: { kind: "keyPending" } });
    const m4 = locked("m4", BASE + 4 * MINUTE, LOCAL);
    const m3 = locked("m3", BASE + 3 * MINUTE, LOCAL);
    const m2 = locked("m2", BASE + 2 * MINUTE, PEER);
    const m1 = locked("m1", BASE + MINUTE, PEER);
    const first = groupScopedMessages([m4, m3, m2, m1], null, NONE_BLOCKED);
    expect(ids(first)).toEqual([["m1", "m2"], ["m3", "m4"]]);
    expect([...(first[0].keyPendingStarts ?? [])]).toEqual(["m1"]);
    expect([...(first[1].keyPendingStarts ?? [])]).toEqual([]);
    const next = reuseScopedGroups(first, groupScopedMessages([
      m4,
      m3,
      // m1 and m2 unlock: the run now starts at m3, in the group whose messages did not change.
      message("m2", PEER, BASE + 2 * MINUTE),
      message("m1", PEER, BASE + MINUTE),
    ], null, NONE_BLOCKED));
    expect(next[0]).not.toBe(first[0]);
    expect(next[1].messages[0]).toBe(m3);
    expect(next[1].messages[1]).toBe(m4);
    expect(next[1]).not.toBe(first[1]);
    expect([...(next[1].keyPendingStarts ?? [])]).toEqual(["m3"]);
  });

  it("replaces only the groups a new or edited message touched", () => {
    const first = groupScopedMessages([m3, m2, m1], null, NONE_BLOCKED);
    const edited = message("m3", LOCAL, BASE + 3 * MINUTE, {
      content: { kind: "available", text: "edited", attachments: [] },
    });
    const m4 = message("m4", PEER, BASE + 20 * MINUTE);
    const next = reuseScopedGroups(first, groupScopedMessages([m4, edited, m2, m1], null, NONE_BLOCKED));
    expect(ids(next)).toEqual([["m1", "m2"], ["m3"], ["m4"]]);
    expect(next[0]).toBe(first[0]);
    expect(next[1]).not.toBe(first[1]);
    expect(next[1].messages[0]).toBe(edited);
  });

  it("does not reuse an ordinary group for a blocked run with the same messages", () => {
    const first = groupScopedMessages([m2, m1], null, NONE_BLOCKED);
    const next = reuseScopedGroups(first, groupScopedMessages([m2, m1], null, new Set([PEER])));
    expect(next[0]).not.toBe(first[0]);
    expect(next[0].blocked).not.toBeNull();
  });
});
