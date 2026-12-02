import { describe, expect, it } from "vitest";

import {
  encodeNoticeTarget,
  MAX_TARGET_TEXT_CHARS,
  parseNoticeTarget,
  type NoticeTarget,
} from "./noticeTarget";

const ID = "b".repeat(64);
const OTHER = "1".repeat(64);

const TARGETS: NoticeTarget[] = [
  { kind: "channel", spaceId: OTHER, channelId: ID },
  { kind: "direct", peerAccountId: ID },
  { kind: "person", accountId: ID },
  { kind: "direct", peerAccountId: ID, yapp: "c".repeat(32) },
  { kind: "channel", spaceId: OTHER, channelId: ID, yapp: "c".repeat(32) },
];

describe("a notice target", () => {
  it.each(TARGETS)("comes back as it went out: $kind", (target) => {
    expect(parseNoticeTarget(encodeNoticeTarget(target))).toEqual(target);
  });

  it("stays well inside what the desktop keeps", () => {
    for (const target of TARGETS) {
      expect(encodeNoticeTarget(target).length).toBeLessThan(MAX_TARGET_TEXT_CHARS / 4);
    }
  });

  it("keeps only the fields it knows", () => {
    const text = JSON.stringify({ kind: "person", accountId: ID, admin: true, extra: [1] });
    expect(parseNoticeTarget(text)).toEqual({ kind: "person", accountId: ID });
  });

  it.each([
    ["nothing", undefined],
    ["null", null],
    ["a number", 7],
    ["an object", { kind: "person", accountId: ID }],
    ["an empty text", ""],
    ["text that is no JSON", "not json {"],
    ["a JSON string", '"person"'],
    ["a JSON number", "7"],
    ["a JSON null", "null"],
    ["a JSON list", '[{"kind":"person","accountId":"a"}]'],
  ])("is not read from %s", (_name, value) => {
    expect(parseNoticeTarget(value)).toBeNull();
  });

  it.each([
    ["an unknown kind", { kind: "admin", accountId: ID }],
    ["no kind", { accountId: ID }],
    ["a kind that is no text", { kind: 3, accountId: ID }],
    ["a channel without its channel", { kind: "channel", spaceId: ID }],
    ["a channel without its Space", { kind: "channel", channelId: ID }],
    ["a direct target without its peer", { kind: "direct" }],
    ["a person without an account", { kind: "person" }],
    ["an id that is no text", { kind: "person", accountId: 12 }],
    ["an empty id", { kind: "person", accountId: "" }],
    ["an id with a slash", { kind: "person", accountId: "../people" }],
    ["a Yapp that is no id", { kind: "direct", peerAccountId: ID, yapp: "../x" }],
    ["an id with a space", { kind: "person", accountId: "a b" }],
    ["an id with markup", { kind: "person", accountId: "<img src=x>" }],
    ["an id with a line break", { kind: "person", accountId: "a\nb" }],
    ["an id that is too long", { kind: "person", accountId: "f".repeat(129) }],
    ["a Space id that is no text", { kind: "channel", spaceId: null, channelId: ID }],
  ])("is not read from %s", (_name, fields) => {
    expect(parseNoticeTarget(JSON.stringify(fields))).toBeNull();
  });

  it("takes an id of the longest length it allows", () => {
    const accountId = "f".repeat(128);
    expect(parseNoticeTarget(JSON.stringify({ kind: "person", accountId }))).toEqual({
      kind: "person",
      accountId,
    });
  });

  it("is not read from a text past the longest the desktop keeps", () => {
    const padded = JSON.stringify({ kind: "person", accountId: ID, note: "x".repeat(1_100) });
    expect(padded.length).toBeGreaterThan(MAX_TARGET_TEXT_CHARS);
    expect(parseNoticeTarget(padded)).toBeNull();
  });
});
