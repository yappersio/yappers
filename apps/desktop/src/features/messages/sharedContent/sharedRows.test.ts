import { describe, expect, it } from "vitest";

import type { ConversationMessageSnapshot, DmAttachmentSnapshot } from "../../../bridge/backend";
import type { DmSharedContentPage, ScopedSharedContentPage } from "../../../bridge/dmAttachmentsBridge";
import type { ScopedMessage } from "../../../bridge/scopedMessageDto";

import {
  dmSharedRows,
  dmSharedSignal,
  scopedRowHidden,
  scopedSharedRows,
  scopedSharedSignal,
} from "./sharedRows";

const attachment = (name: string, contentId = "c".repeat(64)): DmAttachmentSnapshot => ({
  contentId,
  fileName: name,
  mediaType: "application/pdf",
  plaintextBytes: 2_000,
  state: "not_downloaded",
  failure: null,
  fetchCancelId: null,
});

describe("dmSharedRows", () => {
  it("turns a page into rows keyed by their DM and file or link, with the cursor", () => {
    const page: DmSharedContentPage = {
      entries: [
        {
          deliveryId: "d1".padEnd(32, "0"),
          direction: "incoming",
          createdAtMs: 30,
          item: { kind: "attachment", attachment: attachment("plan.pdf") },
        },
        {
          deliveryId: "d2".padEnd(32, "0"),
          direction: "outgoing",
          createdAtMs: 20,
          item: { kind: "link", url: "https://a.example/x" },
        },
      ],
      nextBeforeSeq: "12",
    };
    const { rows, next } = dmSharedRows(page);
    expect(next).toBe("12");
    expect(rows[0]).toMatchObject({
      kind: "file",
      key: `${"d1".padEnd(32, "0")}:${"c".repeat(64)}`,
      fileName: "plan.pdf",
      mediaType: "application/pdf",
      sizeBytes: 2_000,
      createdAtMs: 30,
      origin: { direction: "incoming", attachment: { fileName: "plan.pdf" } },
    });
    expect(rows[1]).toMatchObject({
      kind: "link",
      key: `${"d2".padEnd(32, "0")}:https://a.example/x`,
      url: "https://a.example/x",
      origin: { direction: "outgoing" },
    });
  });

  it("keys two files of one DM apart, and answers an end with no cursor", () => {
    const delivery = "d3".padEnd(32, "0");
    const page: DmSharedContentPage = {
      entries: [
        {
          deliveryId: delivery,
          direction: "incoming",
          createdAtMs: 1,
          item: { kind: "attachment", attachment: attachment("a.pdf", "1".repeat(64)) },
        },
        {
          deliveryId: delivery,
          direction: "incoming",
          createdAtMs: 1,
          item: { kind: "attachment", attachment: attachment("b.pdf", "2".repeat(64)) },
        },
      ],
      nextBeforeSeq: null,
    };
    const { rows, next } = dmSharedRows(page);
    expect(new Set(rows.map((row) => row.key)).size).toBe(2);
    expect(next).toBeNull();
  });
});

describe("scopedSharedRows", () => {
  it("turns a channel page into rows keyed by their message and file or link", () => {
    const page: ScopedSharedContentPage = {
      entries: [
        {
          createOperationId: "o1".padEnd(64, "0"),
          authorAccountId: "a".repeat(64),
          authorDisplayName: null,
          originAccountId: "a".repeat(64),
          createdAtMs: 9,
          item: {
            kind: "attachment",
            attachment: {
              originOperationId: "f".repeat(64),
              fileName: "photo.png",
              mediaType: "image/png",
              ciphertextBytes: 3_000,
              plaintextBytes: 2_500,
              state: "available",
            },
          },
        },
        {
          createOperationId: "o2".padEnd(64, "0"),
          authorAccountId: "b".repeat(64),
          authorDisplayName: null,
          originAccountId: null,
          createdAtMs: 8,
          item: { kind: "link", url: "https://b.example" },
        },
      ],
      nextCursor: "abc",
    };
    const { rows, next } = scopedSharedRows(page);
    expect(next).toBe("abc");
    expect(rows[0]).toMatchObject({
      kind: "file",
      key: `${"o1".padEnd(64, "0")}:${"f".repeat(64)}`,
      fileName: "photo.png",
      sizeBytes: 2_500,
      origin: { authorAccountId: "a".repeat(64), attachment: { state: "available" } },
    });
    expect(rows[1]).toMatchObject({
      kind: "link",
      url: "https://b.example",
      origin: { authorAccountId: "b".repeat(64) },
    });
    expect(rows[1]?.origin).not.toHaveProperty("attachment");
  });
});

function dm(deliveryId: string, text: string, files = 0): ConversationMessageSnapshot {
  return {
    direction: "incoming",
    peerAccountId: "p",
    deliveryId,
    packetId: `packet-${deliveryId}`,
    createdAtMs: 1,
    admittedAtMs: 1,
    archiveSeq: deliveryId,
    text,
    replyTo: null,
    attachments: Array.from({ length: files }, (_unused, index) =>
      attachment(`f${index}.pdf`, String(index).repeat(64)),
    ),
  };
}

describe("dmSharedSignal", () => {
  it("is null while the newest messages share nothing", () => {
    expect(dmSharedSignal([dm("3", "hello"), dm("2", "see you")])).toBeNull();
    expect(dmSharedSignal([])).toBeNull();
  });

  it("changes when a message with a file or a link arrives among the newest", () => {
    const before = dmSharedSignal([dm("2", "hi"), dm("1", "hello")]);
    const withFile = dmSharedSignal([dm("3", "look", 1), dm("2", "hi")]);
    const withLink = dmSharedSignal([dm("4", "read https://a.example/x"), dm("3", "look", 1)]);
    expect(before).toBeNull();
    expect(withFile).toBe("3");
    expect(withLink).toBe("4,3");
  });

  it("keeps the signal when only a plain message arrives", () => {
    const first = dmSharedSignal([dm("3", "look", 1), dm("2", "hi")]);
    const second = dmSharedSignal([dm("4", "thanks"), dm("3", "look", 1), dm("2", "hi")]);
    expect(second).toBe(first);
  });
});

function channelMessage(id: string, text: string | null, files = 0): ScopedMessage {
  return {
    messageId: `m-${id}`,
    createOperationId: id,
    authorAccountId: "a",
    authorDeviceId: "d",
    createdAtMs: 1,
    edited: false,
    content: {
      kind: "available",
      text,
      attachments: Array.from({ length: files }, (_unused, index) => ({
        originOperationId: `att-${index}`,
        fileName: `f${index}.pdf`,
        mediaType: "application/pdf",
        ciphertextBytes: 10,
        plaintextBytes: 10,
        state: "available" as const,
      })),
    },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
  };
}

describe("scopedSharedSignal", () => {
  it("tells the channel's newest messages that share files or links", () => {
    expect(scopedSharedSignal([channelMessage("o3", "plain"), channelMessage("o2", "a")])).toBeNull();
    expect(
      scopedSharedSignal([
        channelMessage("o4", null, 2),
        channelMessage("o3", "docs at https://a.example"),
        channelMessage("o2", "x"),
      ]),
    ).toBe("o4,o3");
  });

  it("skips a message that is not readable text", () => {
    const deleted: ScopedMessage = { ...channelMessage("o5", "https://a.example"), content: { kind: "deleted" } };
    expect(scopedSharedSignal([deleted])).toBeNull();
  });
});

describe("scopedRowHidden (test round 1, T29j)", () => {
  const BLOCKED = "b".repeat(64);
  const FRIEND = "f".repeat(64);
  const page = (authorAccountId: string): ScopedSharedContentPage => ({
    entries: [
      {
        createOperationId: "1".repeat(64),
        authorAccountId,
        authorDisplayName: null,
        originAccountId: null,
        createdAtMs: 5,
        item: { kind: "link", url: "https://a.example/x" },
      },
      {
        createOperationId: "2".repeat(64),
        authorAccountId,
        authorDisplayName: null,
        originAccountId: authorAccountId,
        createdAtMs: 4,
        item: {
          kind: "attachment",
          attachment: {
            originOperationId: "3".repeat(64),
            fileName: "plan.pdf",
            mediaType: "application/pdf",
            ciphertextBytes: 30,
            plaintextBytes: 10,
            state: "available",
          },
        },
      },
    ],
    nextCursor: null,
  });

  it("hides a blocked author's files and links, and only theirs", () => {
    const hidden = scopedRowHidden(new Set([BLOCKED]));
    const blockedRows = scopedSharedRows(page(BLOCKED)).rows;
    expect(blockedRows.map((row) => row.kind)).toEqual(["link", "file"]);
    expect(blockedRows.every((row) => hidden(row))).toBe(true);
    expect(scopedSharedRows(page(FRIEND)).rows.some((row) => hidden(row))).toBe(false);
  });

  it("hides nothing while nobody is blocked, and lets go when an author is unblocked", () => {
    const rows = scopedSharedRows(page(BLOCKED)).rows;
    expect(rows.some((row) => scopedRowHidden(new Set())(row))).toBe(false);
    const blocked = new Set([BLOCKED]);
    expect(rows.every((row) => scopedRowHidden(blocked)(row))).toBe(true);
    blocked.delete(BLOCKED);
    expect(rows.some((row) => scopedRowHidden(blocked)(row))).toBe(false);
  });
});
