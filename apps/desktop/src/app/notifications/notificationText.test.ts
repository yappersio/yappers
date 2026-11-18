import { describe, expect, it } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import {
  MAX_NOTICE_BODY,
  chatLockedNotice,
  channelNotice,
  directNotice,
  friendAcceptedNotice,
  friendRequestNotice,
  friendRequestsNotice,
  noticeExcerpt,
  type ChannelNoticeInput,
} from "./notificationText";

const en = enCatalog.notifications.toast;
const tr = trCatalog.notifications.toast;

function channelInput(overrides: Partial<ChannelNoticeInput> = {}): ChannelNoticeInput {
  return {
    spaceName: "Atlas",
    channelName: "general",
    sender: "Alice",
    text: "lunch at noon?",
    mention: false,
    showContent: true,
    ...overrides,
  };
}

describe("noticeExcerpt", () => {
  it("folds whitespace to one line", () => {
    expect(noticeExcerpt("  two\n\nlines\t and   spaces  ")).toBe("two lines and spaces");
  });

  it("keeps a text that fits, and cuts a longer one with an ellipsis", () => {
    const fits = "x".repeat(MAX_NOTICE_BODY);
    expect(noticeExcerpt(fits)).toBe(fits);
    const cut = noticeExcerpt("x".repeat(MAX_NOTICE_BODY + 40));
    expect(Array.from(cut)).toHaveLength(MAX_NOTICE_BODY);
    expect(cut.endsWith("\u{2026}")).toBe(true);
  });

  it("cuts by characters, never through an emoji", () => {
    const cut = noticeExcerpt("\u{1F600}".repeat(50), 10);
    expect(Array.from(cut)).toHaveLength(10);
    expect(cut.endsWith("\u{2026}")).toBe(true);
    expect(cut).not.toContain("\u{fffd}");
  });

  it("leaves nothing of an empty text", () => {
    expect(noticeExcerpt("")).toBe("");
    expect(noticeExcerpt(" \n\t ")).toBe("");
  });
});

describe("a Space channel notice", () => {
  it("is titled Space > #channel, with the sender and the text as the body", () => {
    expect(channelNotice(en, channelInput())).toEqual({
      title: "Atlas \u{203a} #general",
      body: "Alice: lunch at noon?",
    });
  });

  it("says a mention mentioned the reader", () => {
    expect(channelNotice(en, channelInput({ mention: true }))).toEqual({
      title: "Atlas \u{203a} #general",
      body: "Alice mentioned you: lunch at noon?",
    });
  });

  it("shows only the text when the device knows no sender name", () => {
    expect(channelNotice(en, channelInput({ sender: null })).body).toBe("lunch at noon?");
    expect(channelNotice(en, channelInput({ sender: "  ", mention: true })).body).toBe("lunch at noon?");
  });

  it("says only that there is a new message when the content is off", () => {
    expect(channelNotice(en, channelInput({ showContent: false }))).toEqual({
      title: "Atlas \u{203a} #general",
      body: "New message",
    });
    expect(channelNotice(en, channelInput({ showContent: false, mention: true })).body).toBe("New mention");
  });

  it("says a new message when the message has no readable text", () => {
    expect(channelNotice(en, channelInput({ text: "" })).body).toBe("New message");
    expect(channelNotice(en, channelInput({ text: "   ", mention: true })).body).toBe("New mention");
  });

  it("titles with the channel alone while the Space's name is not known", () => {
    expect(channelNotice(en, channelInput({ spaceName: null })).title).toBe("#general");
    expect(channelNotice(en, channelInput({ spaceName: "  " })).title).toBe("#general");
  });

  it("cuts a long message", () => {
    const body = channelNotice(en, channelInput({ text: "word ".repeat(100) })).body;
    expect(Array.from(body).length).toBeLessThanOrEqual(MAX_NOTICE_BODY + "Alice: ".length);
    expect(body.endsWith("\u{2026}")).toBe(true);
  });

  it("speaks Turkish from the Turkish catalog", () => {
    expect(channelNotice(tr, channelInput({ mention: true })).body).toBe("Alice senden bahsetti: lunch at noon?");
    expect(channelNotice(tr, channelInput({ showContent: false })).body).toBe("Yeni mesaj");
  });
});

describe("a direct message notice", () => {
  it("is titled with the sender, the body the text", () => {
    expect(directNotice(en, { sender: "Alice", text: "  hi\nthere ", showContent: true })).toEqual({
      title: "Alice",
      body: "hi there",
    });
  });

  it("says only that there is a new message when the content is off or empty", () => {
    expect(directNotice(en, { sender: "Alice", text: "secret", showContent: false })).toEqual({
      title: "Alice",
      body: "New message",
    });
    expect(directNotice(tr, { sender: "Alice", text: "", showContent: true }).body).toBe("Yeni mesaj");
  });
});

describe("a Space invite or join link in a notice", () => {
  const invite = `yapinvite1:${"A".repeat(40)}`;
  const join = `yapjoin1:${"B".repeat(40)}`;
  const deepLink = `yappers://spaces/join?link=${invite}`;

  it("shows as words, never as the link", () => {
    expect(directNotice(en, { sender: "Alice", text: invite, showContent: true }).body).toBe("Invite link");
    expect(directNotice(en, { sender: "Alice", text: `join us: ${join} tonight`, showContent: true }).body).toBe(
      "join us: Invite link tonight",
    );
    expect(channelNotice(en, channelInput({ text: `here ${deepLink}.` })).body).toBe("Alice: here Invite link.");
    expect(directNotice(tr, { sender: "Alice", text: invite, showContent: true }).body).toBe("Davet bağlantısı");
  });

  it("leaves the hidden-content notice as it was", () => {
    expect(directNotice(en, { sender: "Alice", text: invite, showContent: false }).body).toBe("New message");
  });

  it("never lets the link's characters through, however long the message", () => {
    const body = directNotice(en, { sender: "Alice", text: `${"x ".repeat(70)}${invite}`, showContent: true }).body;
    expect(body).not.toContain("yapinvite1");
    expect(body).not.toContain("AAAA");
  });
});

describe("a lookup code in a notice", () => {
  const codeBody = "AAAQEAYEAUDAOCAJBIFQYDIOB4";
  const code = `YAPPERS:${codeBody}`;
  const link = `https://yapp.contact/#${codeBody}`;

  it("hides a direct message's code as a plain code, and its link as a friend code", () => {
    expect(directNotice(en, { sender: "Alice", text: code, showContent: true })).toEqual({
      title: "Alice",
      body: "Code",
    });
    for (const text of [link, `http://yapp.contact/#${codeBody}`, `yapp.contact/#${codeBody}`, `HTTPS://YAPP.CONTACT/#${codeBody}`]) {
      expect(directNotice(en, { sender: "Alice", text, showContent: true }).body).toBe("Friend code");
    }
    // The old host is no link spelling any more.
    expect(directNotice(en, { sender: "Alice", text: `https://yappers.io/#${codeBody}`, showContent: true }).body)
      .toBe(`https://yappers.io/#${codeBody}`);
  });

  it("does not name a direct chat's raw code a friend code, since it may be a Space's", () => {
    expect(directNotice(en, { sender: "Alice", text: code, showContent: true }).body).not.toBe("Friend code");
    expect(directNotice(tr, { sender: "Alice", text: code, showContent: true }).body).not.toBe("Arkadaş kodu");
  });

  it("hides a channel message's code as an invite link, and its link as a friend code", () => {
    expect(channelNotice(en, channelInput({ text: code })).body).toBe("Alice: Invite link");
    expect(channelNotice(en, channelInput({ text: `join ${link}` })).body).toBe("Alice: join Friend code");
    expect(channelNotice(en, channelInput({ text: `join yapp.contact/#${codeBody}` })).body).toBe(
      "Alice: join Friend code",
    );
  });

  it("reads a code in any case, with spaces or dashes between its groups", () => {
    for (const text of [
      code.toLowerCase(),
      "YAPPERS: AAAQ EAYE AUDA OCAJ BIFQ YDIO B4",
      "yappers:AAAQ-EAYE-AUDA-OCAJ-BIFQ-YDIO-B4",
    ]) {
      expect(directNotice(en, { sender: "Alice", text, showContent: true }).body).toBe("Code");
    }
  });

  it("hides a code whose prefix carries whitespace, or that is glued to a word", () => {
    for (const text of [
      `YAPPERS : ${codeBody}`,
      `YAP PERS:\n${codeBody}`,
      `joinx${code}`,
    ]) {
      const body = directNotice(en, { sender: "Alice", text, showContent: true }).body;
      expect(body).toContain("Code");
      expect(body).not.toContain("YAPPERS");
      expect(body).not.toContain(codeBody);
    }
  });

  it("hides the whole code before punctuation and keeps the words around it", () => {
    const excerpt = directNotice(en, { sender: "Alice", text: `code ${code}, then talk`, showContent: true });
    expect(excerpt.body).toBe("code Code, then talk");
    expect(excerpt.body).not.toContain("AAAQ");
    expect(excerpt.body).not.toContain(codeBody);
  });

  it("leaves a longer run alone rather than hiding only its first 26 characters", () => {
    const excerpt = directNotice(en, { sender: "Alice", text: `${code}X`, showContent: true });
    expect(excerpt.body).toBe(`${code}X`);
  });

  it("leaves the hidden-content notice as it was", () => {
    expect(directNotice(en, { sender: "Alice", text: code, showContent: false }).body).toBe("New message");
    expect(channelNotice(en, channelInput({ text: code, showContent: false })).body).toBe("New message");
  });

  it("speaks Turkish for the new labels", () => {
    expect(tr.friendCode).toBe("Arkadaş kodu");
    expect(tr.code).toBe("Kod");
    expect(directNotice(tr, { sender: "Alice", text: code, showContent: true }).body).toBe("Kod");
    expect(directNotice(tr, { sender: "Alice", text: link, showContent: true }).body).toBe("Arkadaş kodu");
    expect(channelNotice(tr, channelInput({ text: code })).body).toBe("Alice: Davet bağlantısı");
    expect(channelNotice(tr, channelInput({ text: link })).body).toBe("Alice: Arkadaş kodu");
  });

  it("never lets the code's characters through, however long the message", () => {
    const excerpt = directNotice(en, { sender: "Alice", text: `${"x ".repeat(70)}${code}`, showContent: true }).body;
    expect(excerpt).not.toContain("YAPPERS");
    expect(excerpt).not.toContain("AAAQ");
    expect(excerpt).not.toContain(codeBody);
    expect(excerpt.endsWith("Code")).toBe(true);
  });
});

describe("friend notices", () => {
  it("name the person", () => {
    expect(friendRequestNotice(en, "Alice")).toEqual({
      title: "New friend request",
      body: "Alice wants to be your friend.",
    });
    expect(friendAcceptedNotice(en, "Alice")).toEqual({
      title: "Friend request accepted",
      body: "Alice accepted your friend request.",
    });
    expect(friendRequestNotice(tr, "Alice").title).toBe("Yeni arkada\u{15f}l\u{131}k iste\u{11f}i");
  });

  it("tell a burst as one count", () => {
    expect(friendRequestsNotice(en, "3")).toEqual({
      title: "New friend requests",
      body: "3 people want to be your friends.",
    });
    expect(friendRequestsNotice(tr, "3").body).toBe(
      "3 ki\u{15f}i seninle arkada\u{15f} olmak istiyor.",
    );
  });
});

describe("a locked chat's notice", () => {
  it("keeps no sender or text and marks itself locked in both catalogs", () => {
    const words = [
      { one: en.newMessage, many: en.newMessages("{count}"), copy: en },
      { one: trCatalog.chatLock.noticeOne, many: trCatalog.chatLock.noticeMany, copy: tr },
    ];
    for (const { one, many, copy } of words) {
      const notice = chatLockedNotice(
        copy,
        { kind: "direct", peerAccountId: "p".repeat(64) },
        { noticeOne: one, noticeMany: many },
      );
      expect(notice.title).toBe(copy.lockedTitle);
      expect(notice.body).toBe(one);
      expect(notice.locked).toBe(true);
      expect(notice.target).toEqual({ kind: "direct", peerAccountId: "p".repeat(64) });
      expect(JSON.stringify(notice)).not.toContain("MARKER");
    }
    expect(trCatalog.chatLock.noticeOne).toBe("Yeni mesaj");
  });
});
