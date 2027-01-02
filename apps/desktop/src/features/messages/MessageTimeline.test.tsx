import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";

import type {
  ConversationMessageSnapshot,
  DmAttachmentSnapshot,
  PacketDeliveryResponse,
} from "../../bridge/backend";
import { parseConversationPage } from "../../bridge/conversationDto";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, countRole, hasPart, parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import { forwardPayload } from "../forward/forwardModel";
import { cancelOutcome } from "./DeliveryIndicator";
import { MessageTimeline } from "./MessageTimeline";

// Previews stay off until the device setting is read, and static rendering sees only that first
// state; these tests render with the Standard default, previews on.
vi.mock("../messageBody/linkPreviewsSettingsStore", async (original) => ({
  ...(await original<typeof import("../messageBody/linkPreviewsSettingsStore")>()),
  usePreviewsEnabled: () => true,
  usePreviewsAllowed: () => true,
}));

// What a row would forward, read as it builds its menu.
vi.mock("../forward/forwardModel", async (original) => {
  const real = await original<typeof import("../forward/forwardModel")>();
  return { ...real, forwardPayload: vi.fn(real.forwardPayload) };
});

const ACCOUNT_ID = "a".repeat(64);
const PEER_ACCOUNT_ID = "b".repeat(64);
const BASE_MS = 1_700_000_000_000;

function fixture(
  overrides: Partial<ConversationMessageSnapshot> = {},
): ConversationMessageSnapshot {
  return {
    archiveSeq: "1",
    deliveryId: "delivery-1",
    packetId: "packet-1",
    peerAccountId: PEER_ACCOUNT_ID,
    direction: "incoming",
    text: "hello",
    replyTo: null,
    attachments: [],
    createdAtMs: BASE_MS,
    admittedAtMs: BASE_MS,
    ...overrides,
  };
}

function verified(deliveryId: string): PacketDeliveryResponse {
  return {
    revision: 1,
    snapshot: null,
    accountId: ACCOUNT_ID,
    peerAccountId: PEER_ACCOUNT_ID,
    deliveryId,
    packetId: `packet-${deliveryId}`,
    deliveryPath: "direct_receipt",
    receiptVerified: true,
    outboxPending: false,
    deliveryStateDegraded: false,
    snapshotRefreshFailed: false,
  };
}

/** Newest first, as the conversation store holds them. */
function render(
  newestFirst: readonly ConversationMessageSnapshot[],
  sendResponses: Record<string, PacketDeliveryResponse> = {},
  onLoadNewer?: () => void,
) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <MessageTimeline
          scopeKey="scope-1"
          accountId={ACCOUNT_ID}
          selfName="Deniz"
          peer={{ accountId: PEER_ACCOUNT_ID, name: "Aiko Tanaka" }}
          messages={newestFirst}
          pending={[]}
          rowKeys={new Map()}
          nextBeforeSeq={null}
          readThroughSeq={null}
          olderStatus="idle"
          olderErrorCode={null}
          onLoadNewer={onLoadNewer}
          onJumpToNewest={async () => true}
          onLoadOlder={() => {}}
          onVisibleIncoming={() => {}}
          sendResponses={sendResponses}
          activityItems={[]}
          onDeliveryChanged={() => {}}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

it("offers Jump to newest even at the bottom of an archived DM page", () => {
  expect(render([fixture()], {}, vi.fn())).toContain('data-part="jump" data-state="open"');
  expect(render([fixture()])).toContain('data-part="jump" data-state="closed"');
});

/** The text of every message body, in reading order. */
function bodies(html: string): string[] {
  const found: string[] = [];
  const visit = (node: MarkupNode) => {
    if (node.attrs["data-scope"] === "message-row" && node.attrs["data-part"] === "body") {
      found.push(textContent(node));
    }
    node.children.forEach(visit);
  };
  visit(parseMarkup(html));
  return found;
}

// Test round 1, T7: every Space invitation link in a message gets a card under its text, in a
// conversation as in a Space; a message that is nothing but one link shows the card alone. A
// static render cannot ask the backend, so the cards here are as they wait for their answer (the
// states they show are the invite card's own tests).
describe("MessageTimeline Space-invitation cards", () => {
  const inviteLink = `yapinvite1:${"A".repeat(20)}`;
  const cards = (html: string): number =>
    (html.match(/role="group" aria-label="Space invitation"/g) ?? []).length;

  it("shows a message that is one invite link as its card alone, not the raw text", () => {
    const html = render([fixture({ text: inviteLink })]);
    expect(cards(html)).toBe(1);
    expect(bodies(html)).toEqual([]);
    expect(html).not.toContain(inviteLink);
  });

  it("shows Join at once, and does not look an invitation up merely to draw it", () => {
    const html = render([fixture({ text: inviteLink })]);
    expect(html).toContain("Load preview");
    expect(html).not.toContain("Looking up this invitation");
    const join = byRole(html, "button", "Join Space invitation");
    expect(join).not.toBeNull();
    expect(join!.attrs["disabled"]).toBeUndefined();
  });

  it("shows the yappers://spaces/join deep-link form as the same card", () => {
    const html = render([fixture({ text: `yappers://spaces/join?link=${inviteLink}` })]);
    expect(cards(html)).toBe(1);
    expect(bodies(html)).toEqual([]);
  });

  it("keeps the text of a longer message, the link in it shortened, and adds the card", () => {
    const html = render([
      fixture({ deliveryId: "d2", archiveSeq: "2", text: `come join: ${inviteLink}` }),
      fixture({ deliveryId: "d1", archiveSeq: "1", text: "hello there" }),
    ]);
    expect(bodies(html)).toEqual(["hello there", `come join: ${inviteLink}`]);
    expect(cards(html)).toBe(1);
    expect(html).toContain('aria-label="Space invitation link"');
  });

  it("gives ordinary text no card", () => {
    expect(cards(render([fixture({ text: "hello there" })]))).toBe(0);
  });

  it("gives each link one card, and at most three to a message", () => {
    const links = ["A", "B", "C", "D", "E"].map((letter) => `yapinvite1:${letter.repeat(20)}`);
    expect(cards(render([fixture({ text: links.join(" ") })]))).toBe(3);
    expect(cards(render([fixture({ text: `${inviteLink} and ${inviteLink} again` })]))).toBe(1);
  });

  it("gives a link in code or in a spoiler no card", () => {
    expect(cards(render([fixture({ text: `\`${inviteLink}\`` })]))).toBe(0);
    expect(cards(render([fixture({ text: `||${inviteLink}||` })]))).toBe(0);
    const fenced = ["```", inviteLink, "```"].join("\n");
    expect(cards(render([fixture({ text: fenced })]))).toBe(0);
  });
});

describe("MessageTimeline groups and ticks", () => {
  it("groups one author's messages within five minutes under one header", () => {
    const html = render([
      fixture({ deliveryId: "d3", archiveSeq: "3", direction: "outgoing", createdAtMs: BASE_MS + 120_000 }),
      fixture({ deliveryId: "d2", archiveSeq: "2", createdAtMs: BASE_MS + 60_000 }),
      fixture({ deliveryId: "d1", archiveSeq: "1", createdAtMs: BASE_MS }),
    ]);
    expect(countRole(html, "group")).toBe(2);
    expect(countRole(html, "article")).toBe(3);
    expect(html).toContain("Aiko Tanaka");
    expect(html).toContain("Deniz");
  });

  it("shows Delivered only with a verified receipt, and no tick on their messages", () => {
    const html = render(
      [
        fixture({ deliveryId: "mine", archiveSeq: "2", direction: "outgoing" }),
        fixture({ deliveryId: "theirs", archiveSeq: "1" }),
      ],
      { mine: verified("mine") },
    );
    expect(byRole(html, "img", "Delivered")).not.toBeNull();
    expect(html.match(/data-scope="delivery-tick" data-part="root"/g)).toHaveLength(1);
  });

  it("shows no tick on an own message the projection knows nothing about", () => {
    const html = render([fixture({ deliveryId: "mine", direction: "outgoing" })]);
    expect(hasPart(html, "delivery-tick", "root")).toBe(false);
  });

  it("keeps the New messages divider at full strength for the visit", () => {
    const html = render([
      fixture({ deliveryId: "new", archiveSeq: "2", createdAtMs: BASE_MS + 600_000 }),
      fixture({ deliveryId: "old", archiveSeq: "1" }),
    ]);
    const divider = html.match(/<[^>]*data-part="new-divider"[^>]*>/)?.[0];
    expect(divider).toBeDefined();
    expect(divider).toContain('aria-label="New messages"');
    expect(divider).not.toContain("data-read");
  });

  // Decision 2026-12-04: a history opens with one quiet divider line, not a block; an empty
  // conversation keeps the person and a hello.
  it("opens with the conversation's start divider once no older page is left", () => {
    const html = render([fixture()]);
    expect(hasPart(html, "messages-start", "root")).toBe(false);
    const head = parseMarkup(html);
    const found: MarkupNode[] = [];
    const visit = (node: MarkupNode) => {
      if (node.attrs["data-part"] === "date-divider" && node.attrs["data-kind"] === "start") found.push(node);
      node.children.forEach(visit);
    };
    visit(head);
    expect(found).toHaveLength(1);
    expect(found[0]!.attrs.role).toBe("separator");
    expect(found[0]!.attrs["aria-label"]).toBe("Start of the conversation on this device");
    expect(textContent(found[0]!)).toBe("Start of the conversation on this device");
  });

  it("keeps the person and a hello for an empty conversation", () => {
    const html = render([]);
    expect(hasPart(html, "messages-start", "root")).toBe(true);
    expect(html).toContain("Say hello.");
    expect(html).not.toContain('data-kind="start"');
  });
});

// Test round 1, T29h: the files a DM carries are a card each under its text.
describe("MessageTimeline files", () => {
  const file = (name: string, state: DmAttachmentSnapshot["state"], index: number): DmAttachmentSnapshot => ({
    contentId: String(index).repeat(64),
    fileName: name,
    mediaType: name.endsWith(".png") ? "image/png" : "application/pdf",
    plaintextBytes: 2_000 * (index + 1),
    state,
    failure: state === "failed" ? "dm_attachment_sender_unreachable" : null,
    fetchCancelId: null,
  });

  it("renders a card per file under the text, each in its own state", () => {
    const html = render([
      fixture({
        text: "the report and a photo",
        attachments: [file("report.pdf", "available", 1), file("photo.png", "not_downloaded", 2)],
      }),
    ]);
    expect(bodies(html)).toEqual(["the report and a photo"]);
    expect(countRole(html, "group")).toBe(3);
    expect(html).toContain("report.pdf");
    expect(html).toContain("photo.png");
    expect(html).toContain('data-attachment-state="available"');
    expect(html).toContain('data-attachment-state="not_downloaded"');
    expect(byRole(html, "button", "Save\u{2026}")).not.toBeNull();
    expect(byRole(html, "button", "Download")).not.toBeNull();
  });

  it("shows only the cards for a message that is files alone", () => {
    const html = render([fixture({ text: "", attachments: [file("report.pdf", "failed", 1)] })]);
    expect(bodies(html)).toEqual([]);
    expect(html).toContain("This file is unavailable from the sender&#x27;s devices right now.");
    expect(byRole(html, "button", "Try again")).not.toBeNull();
  });

  it("gives a message without files no cards", () => {
    const html = render([fixture({ text: "hello" })]);
    expect(html).not.toContain('data-scope="space-attachment"');
  });

  // A caption's provider link gets the embed a text-only message's link gets (a page link has no embed
  // without the sender's embedded preview; receivers never fetch it), sent or received, and the
  // caption sits above the files in the same row, the files' names inside their own tiles.
  it.each(["incoming", "outgoing"] as const)(
    "previews a caption's links and keeps the caption above the files (%s)",
    (direction) => {
      const caption = "ferry https://x.com/jack and https://www.youtube.com/watch?v=dQw4w9WgXcQ";
      const kinds = (html: string) => {
        const found: string[] = [];
        const visit = (node: MarkupNode) => {
          if (node.attrs["data-scope"] === "link-embed" && node.attrs["data-part"] === "root") {
            found.push(node.attrs["data-kind"] ?? "");
          }
          node.children.forEach(visit);
        };
        visit(parseMarkup(html));
        return found;
      };
      const textOnly = render([fixture({ direction, text: caption })]);
      const withFiles = render([fixture({
        direction,
        text: caption,
        attachments: [file("photo.png", "available", 1), file("route.pdf", "available", 2)],
      })]);
      expect(kinds(textOnly)).toEqual(["youtube"]);
      expect(kinds(withFiles)).toEqual(kinds(textOnly));
      expect(bodies(withFiles)).toEqual([caption]);
      const body = withFiles.indexOf('data-scope="message-row" data-part="body"');
      const embeds = withFiles.indexOf('data-scope="message-row" data-part="embeds"');
      const files = withFiles.indexOf('data-scope="message-row" data-part="attachments"');
      expect(body).toBeGreaterThan(-1);
      expect(body).toBeLessThan(embeds);
      expect(embeds).toBeLessThan(files);
      // Nothing of the message follows its files but their own tiles.
      expect(withFiles.lastIndexOf('data-scope="message-row" data-part="body"')).toBe(body);
      expect(withFiles.indexOf("photo.png")).toBeGreaterThan(files);
      expect(withFiles.indexOf("route.pdf")).toBeGreaterThan(files);
    },
  );
});

// The preview a sender embedded for a link: a card under the text with the picture (one of the
// message's own files) inside it, never again in the list of files.
describe("MessageTimeline embedded link previews", () => {
  const jpeg = (index: number): DmAttachmentSnapshot => ({
    contentId: String(index).repeat(64),
    fileName: "link-preview.jpg",
    mediaType: "image/jpeg",
    plaintextBytes: 900,
    state: "available",
    failure: null,
    fetchCancelId: null,
  });
  const photo: DmAttachmentSnapshot = { ...jpeg(5), fileName: "photo.png", mediaType: "image/png" };
  const cardCount = (html: string) =>
    (html.match(/data-scope="link-embed" data-part="root" data-kind="link"/g) ?? []).length;
  const pictureOpeners = (html: string) =>
    (html.match(/aria-label="Preview link-preview\.jpg"/g) ?? []).length;
  const preview = { url: "https://example.com/story", title: "A story", thumbnail: 1 };

  it("draws the card with its picture inside, and keeps the other files in the list", () => {
    const html = render([fixture({
      text: "read https://example.com/story", attachments: [photo, jpeg(1)], linkPreview: preview,
    })]);
    expect(cardCount(html)).toBe(1);
    expect(html).toContain("A story");
    expect(pictureOpeners(html)).toBe(1);
    expect(html).toContain("photo.png");
    const thumbnailAt = html.indexOf('data-part="thumbnail"');
    expect(html.indexOf("photo.png")).toBeGreaterThan(thumbnailAt);
  });

  it("forwards the message's own files without the preview's picture", () => {
    render([fixture({ text: "read https://example.com/story", attachments: [photo, jpeg(1)], linkPreview: preview })]);
    const payload = vi.mocked(forwardPayload).mock.results.at(-1)!.value as ReturnType<typeof forwardPayload>;
    expect(payload?.files.map((file) => file.fileName)).toEqual(["photo.png"]);
  });

  it("lists an orphan picture of a dropped preview as a normal file, like any real file of that name", () => {
    // MEDIA-M2 part A: no hiding rule; an undownloaded preview picture is just a file.
    const html = render([fixture({ text: "an edit removed the link", attachments: [jpeg(1)] })]);
    expect(cardCount(html)).toBe(0);
    expect(html).toContain("link-preview.jpg");
    const other = render([fixture({
      text: "files",
      attachments: [{ ...jpeg(2), mediaType: "image/png" }, { ...jpeg(3), fileName: "link-preview.png" }],
    })]);
    expect(other).toContain("link-preview.jpg");
  });

  it("draws no card for an address the text does not link, and still hides the picture file", () => {
    const html = render([fixture({
      text: "see https://example.com/other", attachments: [jpeg(1)],
      linkPreview: { ...preview, thumbnail: 0 },
    })]);
    expect(cardCount(html)).toBe(0);
    expect(pictureOpeners(html)).toBe(0);
    expect(html).not.toContain("link-preview.jpg");
  });
});

// The poster a video's sender made is one more file of the message, named by the message's pairs:
// it never shows in the list of files, while a message without pairs lists every file it has.
describe("MessageTimeline sender-made video posters", () => {
  const video: DmAttachmentSnapshot = {
    contentId: "a".repeat(64),
    fileName: "clip.mp4",
    mediaType: "video/mp4",
    plaintextBytes: 4_000_000,
    state: "available",
    failure: null,
    fetchCancelId: null,
  };
  const poster: DmAttachmentSnapshot = {
    ...video,
    contentId: "b".repeat(64),
    fileName: "poster.jpg",
    mediaType: "image/jpeg",
    plaintextBytes: 20_000,
  };

  it("hides the poster file and keeps the video", () => {
    const html = render([fixture({ text: "my clip", attachments: [video, poster], videoPosters: [{ video: 0, poster: 1 }] })]);
    expect(html).toContain("clip.mp4");
    expect(html).not.toContain("poster.jpg");
  });

  it("forwards the video without its poster, which needs no download either", () => {
    render([fixture({ text: "my clip", attachments: [video, { ...poster, state: "not_downloaded" }], videoPosters: [{ video: 0, poster: 1 }] })]);
    const payload = vi.mocked(forwardPayload).mock.results.at(-1)!.value as ReturnType<typeof forwardPayload>;
    expect(payload?.files.map((file) => [file.fileName, file.available])).toEqual([["clip.mp4", true]]);
  });

  it("lists the poster as an ordinary file when the message names no pair, or a bad one", () => {
    const plain = render([fixture({ text: "my clip", attachments: [video, poster] })]);
    expect(plain).toContain("clip.mp4");
    expect(plain).toContain("poster.jpg");
    const bad = render([fixture({ text: "my clip", attachments: [video, poster], videoPosters: [{ video: 0, poster: 7 }] })]);
    expect(bad).toContain("poster.jpg");
  });
});

// Test round 1, wave 4: a DM's text is drawn as markup with pills for the two people's names, and a
// reply quotes the message it answers above its text, in a conversation as in a Space.
describe("MessageTimeline text", () => {
  const part = (html: string, scope: string, name: string): MarkupNode[] => {
    const found: MarkupNode[] = [];
    const visit = (node: MarkupNode) => {
      if (node.tag !== "#text" && node.attrs["data-scope"] === scope && node.attrs["data-part"] === name) {
        found.push(node);
      }
      node.children.forEach(visit);
    };
    visit(parseMarkup(html));
    return found;
  };
  const row = (html: string) => part(html, "message-row", "row")[0]!;
  const reply = (patch: Partial<NonNullable<ConversationMessageSnapshot["replyTo"]>> = {}) => ({
    deliveryId: "target-1",
    state: "available" as const,
    authorAccountId: PEER_ACCOUNT_ID,
    excerpt: "see you at **six**",
    mentionsReader: false,
    ...patch,
  });

  it("draws the text as markup, and an address as a link that asks first", () => {
    const html = render([fixture({ text: "**bold** and https://example.com/a" })]);
    expect(part(html, "message-markup", "bold")).toHaveLength(1);
    const [link] = part(html, "message-markup", "link");
    expect(link?.attrs["href"]).toBe("https://example.com/a");
  });

  it("draws the reader's name as a pill and tints the row for a message from the peer", () => {
    const html = render([fixture({ text: "hey @Deniz, ready?" })]);
    const [pill] = part(html, "message-markup", "mention");
    expect(textContent(pill!)).toBe("@Deniz");
    expect(pill?.attrs["data-self"]).toBeDefined();
    expect(row(html).attrs["data-mentioned"]).toBeDefined();
  });

  it("draws the peer's name as a pill that does not tint the row", () => {
    const html = render([fixture({ direction: "outgoing", text: "cc @Aiko Tanaka" })]);
    const [pill] = part(html, "message-markup", "mention");
    expect(textContent(pill!)).toBe("@Aiko Tanaka");
    expect(pill?.attrs["data-self"]).toBeUndefined();
    expect(row(html).attrs["data-mentioned"]).toBeUndefined();
  });

  it("does not tint the reader's own message, whatever it says", () => {
    const html = render([fixture({ direction: "outgoing", text: "note to @Deniz" })]);
    expect(part(html, "message-markup", "mention")).toHaveLength(1);
    expect(row(html).attrs["data-mentioned"]).toBeUndefined();
  });

  it("tints a reply to the reader's message that names nobody", () => {
    const html = render([fixture({ text: "ok", replyTo: reply({ mentionsReader: true }) })]);
    expect(part(html, "message-markup", "mention")).toHaveLength(0);
    expect(row(html).attrs["data-mentioned"]).toBeDefined();
  });

  it("quotes the message a reply answers, by its author, above the text", () => {
    const html = render([fixture({ text: "ok", replyTo: reply() })]);
    expect(byRole(html, "button", "Reply to Aiko Tanaka: see you at six. Go to the message.")).not.toBeNull();
    expect(html.indexOf('data-scope="reply-quote"')).toBeLessThan(html.indexOf('data-part="body"'));
  });

  it("names the reader by their own name when the quoted message was theirs", () => {
    const html = render([
      fixture({ text: "ok", replyTo: reply({ authorAccountId: ACCOUNT_ID, excerpt: "on my way" }) }),
    ]);
    expect(byRole(html, "button", "Reply to Deniz: on my way. Go to the message.")).not.toBeNull();
  });

  it("says a message this device does not hold is not available, with nothing to press", () => {
    const html = render([
      fixture({ text: "ok", replyTo: reply({ state: "missing", authorAccountId: null, excerpt: null }) }),
    ]);
    expect(textContent(part(html, "reply-quote", "note")[0]!)).toBe("Original message unavailable");
    expect(part(html, "reply-quote", "root")[0]?.tag).toBe("div");
  });

  it("keeps the text selectable in one body per message", () => {
    const html = render([fixture({ text: "one" }), fixture({ deliveryId: "d2", archiveSeq: "2", text: "two" })]);
    expect(part(html, "message-row", "body").every((body) => body.attrs["data-selectable"] !== undefined)).toBe(
      true,
    );
    expect(bodies(html).sort()).toEqual(["one", "two"]);
  });
});

describe("cancelOutcome", () => {
  const base = { revision: 1, attempted: 0, delivered: 0, deferred: 0, retry: null };

  it("reports a clean cancel", () => {
    expect(cancelOutcome({ ...base, state: "cancelled" })).toBe("cancelled");
  });

  it("does not report cancellation when a delivery already finished", () => {
    expect(cancelOutcome({ ...base, state: null, delivered: 1 })).toBe("nothing");
  });

  it("reports that nothing was cancelled", () => {
    expect(cancelOutcome({ ...base, state: null })).toBe("nothing");
  });
});

// Review C1: the host sends `gif: null` on every DM that is not a GIF. A row parsed from that
// real payload is an ordinary text message, never a "GIF unavailable" card.
describe("MessageTimeline host GIF null", () => {
  it("shows the text of a parsed host message whose gif is null", () => {
    const [parsed] = parseConversationPage({
      revision: 1, locked: false, nextBeforeSeq: null,
      readThroughSeq: null, readThroughCreatedAtMs: null,
      messages: [{
        direction: "incoming", peerAccountId: PEER_ACCOUNT_ID, deliveryId: "d".repeat(32),
        packetId: "c".repeat(64), createdAtMs: BASE_MS, admittedAtMs: BASE_MS, archiveSeq: "1",
        pageCursor: "1", text: "plain words", editedAtMs: null, unreadable: false, replyTo: null,
        attachments: [], gif: null, reactions: [],
      }],
    }).messages;
    expect(parsed.gif).toBeNull();
    const html = render([parsed]);
    expect(bodies(html)).toEqual(["plain words"]);
    expect(html).not.toContain("GIF unavailable");
  });
});

// Review M4: a DM sticker shows as the sticker, not as its text or file card,
// once this device holds its one file.
describe("MessageTimeline DM sticker", () => {
  it("shows a held sticker as the sticker view, with no text or file card", () => {
    const [parsed] = parseConversationPage({
      revision: 1, locked: false, nextBeforeSeq: null,
      readThroughSeq: null, readThroughCreatedAtMs: null,
      messages: [{
        direction: "incoming", peerAccountId: PEER_ACCOUNT_ID, deliveryId: "d".repeat(32),
        packetId: "c".repeat(64), createdAtMs: BASE_MS, admittedAtMs: BASE_MS, archiveSeq: "1",
        pageCursor: "1", text: "", editedAtMs: null, unreadable: false, replyTo: null,
        attachments: [{
          contentId: "e".repeat(64), fileName: "sticker.webp", mediaType: "image/webp",
          plaintextBytes: 300, state: "available", failure: null, fetchCancelId: null, wait: null,
        }],
        gif: null, reactions: [],
        sticker: { title: "wave", width: 64, height: 64, stickerId: "f".repeat(64), pack: null },
      }],
    }).messages;
    expect(parsed.sticker?.title).toBe("wave");
    const html = render([parsed]);
    expect(html).toContain('data-scope="sticker-message"');
    expect(html).not.toContain("sticker.webp");
  });

  it("never offers a download for a sticker the shared store can render", () => {
    const [parsed] = parseConversationPage({
      revision: 1, locked: false, nextBeforeSeq: null,
      readThroughSeq: null, readThroughCreatedAtMs: null,
      messages: [{
        direction: "incoming", peerAccountId: PEER_ACCOUNT_ID, deliveryId: "d".repeat(32),
        packetId: "c".repeat(64), createdAtMs: BASE_MS, admittedAtMs: BASE_MS, archiveSeq: "1",
        pageCursor: "1", text: "", editedAtMs: null, unreadable: false, replyTo: null,
        attachments: [{
          contentId: "e".repeat(64), fileName: "sticker.webp", mediaType: "image/webp",
          plaintextBytes: 300, state: "not_downloaded", failure: null, fetchCancelId: null, wait: null,
        }],
        gif: null, reactions: [],
        sticker: { title: "wave", width: 64, height: 64, stickerId: "f".repeat(64), pack: null },
      }],
    }).messages;
    const html = render([parsed]);
    expect(html).toContain('data-scope="sticker-message"');
    expect(html).not.toContain('data-attachment-state="not_downloaded"');
    expect(byRole(html, "button", "Download")).toBeNull();
  });
});

// After a restore, your own message that came back from a friend's copy is not author-verified:
// it wears a marker saying so. A friend's own messages from the same copy need none.
describe("MessageTimeline friend-copy marker", () => {
  it("marks your own message that came from a friend's copy, naming the friend", () => {
    const html = render([fixture({ direction: "outgoing", text: "mine", friendCopy: true })]);
    expect(html).toContain("data-friend-copy-marker");
    expect(html).toContain("restored from Aiko Tanaka");
  });

  it("does not mark an ordinary own message or a friend's message from their copy", () => {
    expect(render([fixture({ direction: "outgoing", text: "mine" })])).not.toContain("data-friend-copy-marker");
    expect(render([fixture({ direction: "incoming", text: "theirs", friendCopy: true })])).not.toContain("data-friend-copy-marker");
  });
});
