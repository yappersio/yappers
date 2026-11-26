import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";

import {
  CHANNEL_TOPIC_MAX_BYTES,
  channelChatChange,
  channelDraftChanged,
  channelDraftOf,
  channelTopicError,
  channelUpdateFor,
  normalizeChannelTopic,
} from "./scopedChannelEditModel";

const CHANNEL = { name: "general", topic: "Where we plan\nthe trip", icon: "crown" };

describe("normalizeChannelTopic", () => {
  it("keeps line feeds and trims the ends", () => {
    expect(normalizeChannelTopic("  Plans\nand dates \n ")).toBe("Plans\nand dates");
  });

  it("turns Windows and old Mac line breaks into line feeds", () => {
    expect(normalizeChannelTopic("one\r\ntwo\rthree")).toBe("one\ntwo\nthree");
  });

  it("drops the control characters a paste brings along", () => {
    expect(normalizeChannelTopic("ta\tb\u0000c\u0007d\u009fe")).toBe("tabcde");
  });

  it("leaves other scripts and emoji alone", () => {
    expect(normalizeChannelTopic("Sabah 09:00'da buluşuyoruz \u{1F30A}")).toBe(
      "Sabah 09:00'da buluşuyoruz \u{1F30A}",
    );
  });
});

describe("channelTopicError", () => {
  it("accepts a topic that fits the wire, counting bytes rather than letters", () => {
    expect(channelTopicError("a".repeat(CHANNEL_TOPIC_MAX_BYTES), enCatalog)).toBeNull();
    expect(channelTopicError("ç".repeat(CHANNEL_TOPIC_MAX_BYTES / 2), enCatalog)).toBeNull();
  });

  it("refuses one that does not", () => {
    expect(channelTopicError("a".repeat(CHANNEL_TOPIC_MAX_BYTES + 1), enCatalog)).toBe("That topic is too long.");
    expect(channelTopicError("ç".repeat(CHANNEL_TOPIC_MAX_BYTES / 2 + 1), enCatalog)).toBe(
      "That topic is too long.",
    );
  });

  it("does not count the whitespace the backend trims away", () => {
    expect(channelTopicError(`${" ".repeat(50)}${"a".repeat(CHANNEL_TOPIC_MAX_BYTES)}`, enCatalog)).toBeNull();
  });
});

describe("channelUpdateFor", () => {
  it("starts from the channel as listed, so nothing is changed", () => {
    expect(channelUpdateFor(CHANNEL, channelDraftOf(CHANNEL))).toBeNull();
    expect(channelDraftChanged(CHANNEL, channelDraftOf(CHANNEL))).toBe(false);
  });

  it("sends only the field that changed", () => {
    const draft = channelDraftOf(CHANNEL);
    expect(channelUpdateFor(CHANNEL, { ...draft, name: "plans" })).toEqual({ name: "plans" });
    expect(channelUpdateFor(CHANNEL, { ...draft, topic: "Dates" })).toEqual({ topic: "Dates" });
    expect(channelUpdateFor(CHANNEL, { ...draft, icon: "castle" })).toEqual({ icon: "castle" });
  });

  it("sends several changes together", () => {
    expect(
      channelUpdateFor(CHANNEL, { name: "plans", topic: "Dates", icon: null }),
    ).toEqual({ name: "plans", topic: "Dates", icon: null });
  });

  it("clears the topic when it was emptied and the icon when it was removed", () => {
    const draft = channelDraftOf(CHANNEL);
    expect(channelUpdateFor(CHANNEL, { ...draft, topic: "  \n " })).toEqual({ topic: "" });
    expect(channelUpdateFor(CHANNEL, { ...draft, icon: null })).toEqual({ icon: null });
  });

  it("reads a name or topic that differs only in the ends the way the backend does", () => {
    const draft = channelDraftOf(CHANNEL);
    expect(channelUpdateFor(CHANNEL, { ...draft, name: "  general " })).toBeNull();
    expect(channelUpdateFor(CHANNEL, { ...draft, topic: "\nWhere we plan\r\nthe trip  " })).toBeNull();
  });

  it("treats a channel with no topic and no icon as holding empty ones", () => {
    const bare = { name: "general", topic: null, icon: null };
    expect(channelUpdateFor(bare, channelDraftOf(bare))).toBeNull();
    expect(channelUpdateFor(bare, { name: "general", topic: "Plans", icon: null })).toEqual({ topic: "Plans" });
  });
});

describe("an app or voice channel's own chat", () => {
  const app = { ...CHANNEL, channelType: "app" as const, chatChannelId: "c".repeat(64) };

  it("starts from the chat the list shows, or none", () => {
    expect(channelDraftOf(app).chat).toBe("c".repeat(64));
    expect(channelDraftOf({ ...app, chatChannelId: undefined }).chat).toBeNull();
  });

  it("turns the chat off, or on to another text channel, and nothing when unchanged", () => {
    const draft = channelDraftOf(app);
    expect(channelChatChange(app, draft)).toBeNull();
    expect(channelDraftChanged(app, draft)).toBe(false);
    expect(channelChatChange(app, { ...draft, chat: null })).toEqual({ chat: null });
    expect(channelDraftChanged(app, { ...draft, chat: null })).toBe(true);
    expect(channelChatChange(app, { ...draft, chat: "d".repeat(64) })).toEqual({ chat: "d".repeat(64) });
    // The chat is never part of the name, topic and icon update.
    expect(channelUpdateFor(app, { ...draft, chat: null })).toBeNull();
  });

  it("is no setting of a text channel", () => {
    expect(channelChatChange(CHANNEL, { ...channelDraftOf(CHANNEL), chat: "d".repeat(64) })).toBeNull();
  });
});
