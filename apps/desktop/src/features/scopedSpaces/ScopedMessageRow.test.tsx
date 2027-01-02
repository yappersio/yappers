import { isValidElement, type ReactElement, type ReactNode } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";

type ScopedAvailableAttachment = Extract<ScopedMessage["content"], { kind: "available" }>["attachments"][number];
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, parseMarkup, textContent, type MarkupNode } from "../../test/markup";

import { enCatalog } from "../../i18n/catalogs/en";
import { confirmQueue } from "../../shared/ui/overlay/useConfirm";
import type { SendStatus } from "../../state/sendQueue";
import { MentionEnvironmentProvider } from "../messageBody/mentionEnvironment";
import { SpaceReplyJumpProvider, type SpaceReplyJump } from "../messageBody/replyJump";

import { forwardPayload } from "../forward/forwardModel";
import {
  keyPendingInfoTip,
  pendingMessageRow,
  ScopedMessageRow,
  type ScopedMessageRowProps,
} from "./ScopedMessageRow";
import { scopedTimeFormat } from "./scopedTimelineAdapter";
import { pendingScopedMessage, scopedSendQueue } from "./scopedSendQueue";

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

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const LOCAL_ACCOUNT_ID = "c".repeat(64);
const AUTHOR_ACCOUNT_ID = "d".repeat(64);

function message(overrides: Partial<ScopedMessage> = {}): ScopedMessage {
  return {
    messageId: "m".repeat(64),
    createOperationId: "o".repeat(64),
    authorAccountId: AUTHOR_ACCOUNT_ID,
    authorDeviceId: "e".repeat(64),
    createdAtMs: 1_700_000_000_000,
    edited: false,
    content: { kind: "available", text: "hello", attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
    ...overrides,
  };
}

/** The people a "@name" can name in the rows under test, and the names the reader is called. */
interface People {
  names: readonly string[];
  selfNames: readonly string[];
}

const NOBODY: People = { names: [], selfNames: [] };

function render(
  props: Partial<ScopedMessageRowProps> = {},
  locale: "en" | "tr" = "en",
  people: People = NOBODY,
  jump: SpaceReplyJump | null = null,
) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <MentionEnvironmentProvider names={people.names} selfNames={people.selfNames}>
          <SpaceReplyJumpProvider value={jump}>
            <ScopedMessageRow
              spaceId={SPACE_ID}
              channelId={CHANNEL_ID}
              channelName="general"
              message={message()}
              localAccountId={LOCAL_ACCOUNT_ID}
              timeFormat={scopedTimeFormat("en")}
              editing={false}
              highlighted={false}
              canDeleteOthers={false}
              canPin={false}
              canReact={false}
              naming={{
                localAccountId: LOCAL_ACCOUNT_ID,
                localName: null,
                youLabel: "You",
                contacts: [],
                memberNames: new Map(),
              }}
              onEdit={() => {}}
              {...props}
            />
          </SpaceReplyJumpProvider>
        </MentionEnvironmentProvider>
      </I18nProvider>
    </MemoryRouter>,
  );
}

describe("ScopedMessageRow attachments: a peer file name is hostile, untrusted text", () => {
  // Built from `String.fromCharCode`, so this source never embeds a raw
  // right-to-left override (the "Trojan Source" risk the test guards).
  const RIGHT_TO_LEFT_OVERRIDE = String.fromCharCode(0x202e);
  const hostileFileName = `<img src=x onerror=alert(1)>${RIGHT_TO_LEFT_OVERRIDE}gnp.exe`;

  function renderWithHostileAttachment() {
    return render({
      message: message({
        content: {
          kind: "available",
          text: null,
          attachments: [
            {
              originOperationId: "f".repeat(64),
              fileName: hostileFileName,
              mediaType: "application/octet-stream",
              ciphertextBytes: 100,
              plaintextBytes: 90,
              state: "available",
            },
          ],
        },
      }),
    });
  }

  it("never emits the file name as live markup: it is escaped, inert text", () => {
    const html = renderWithHostileAttachment();
    expect(html).not.toContain("<img src=x onerror=alert(1)>");
    expect(html).toContain("&lt;img src=x onerror=alert(1)&gt;");
  });

  it("discloses the bidi override and keeps the full real extension in an isolated LTR name", () => {
    const html = renderWithHostileAttachment();
    expect(html).not.toContain(RIGHT_TO_LEFT_OVERRIDE);
    expect(hasPart(html, "attachment-card", "name")).toBe(true);
    expect(html).toContain("[U+202E]gnp.exe");
    expect(html).toContain('dir="ltr"');
  });

  it("offers Save for an available attachment in its fixed card", () => {
    const html = renderWithHostileAttachment();
    expect(byRole(html, "button", "Save\u2026")).not.toBeNull();
  });
});

describe("ScopedMessageRow actions (design-system 10.2)", () => {
  function ownMessage() {
    return message({
      authorAccountId: LOCAL_ACCOUNT_ID,
      content: { kind: "available", text: "mine", attachments: [] },
    });
  }

  it("puts Edit and Delete in the own message's toolbar", () => {
    const html = render({ message: ownMessage() });
    expect(byRole(html, "toolbar", "Message actions")).not.toBeNull();
    expect(byRole(html, "button", "Edit message")).not.toBeNull();
    expect(byRole(html, "button", "Delete message")).not.toBeNull();
  });

  it("offers no Edit where editing is not offered (search results)", () => {
    const html = render({ message: ownMessage(), onEdit: null });
    expect(byRole(html, "button", "Edit message")).toBeNull();
    expect(byRole(html, "button", "Delete message")).not.toBeNull();
  });

  it("gives other people's messages no toolbar unless the reader may delete them", () => {
    expect(byRole(render(), "toolbar", "Message actions")).toBeNull();
    const moderator = render({ canDeleteOthers: true });
    expect(byRole(moderator, "button", "Delete message")).not.toBeNull();
    expect(byRole(moderator, "button", "Edit message")).toBeNull();
  });

  it("names the row by its author and time and marks the edit", () => {
    const html = render({ editing: true, message: message({ edited: true }) });
    expect(html).toContain("data-editing");
    expect(html).toContain("(edited)");
  });

  it("shows the arrived-after-removal note on the row that carries it, after the edit mark", () => {
    const noted = textContent(parseMarkup(render({ message: message({ edited: true, arrivedAfterRemoval: true }) })));
    expect(noted).toContain(`(edited) · ${enCatalog.scopedSpaces.arrivedAfterRemoval}`);
    const alone = textContent(parseMarkup(render({ message: message({ arrivedAfterRemoval: true }) })));
    expect(alone).toContain(enCatalog.scopedSpaces.arrivedAfterRemoval);
    expect(alone).not.toContain("(edited)");
    const plain = textContent(parseMarkup(render()));
    expect(plain).not.toContain(enCatalog.scopedSpaces.arrivedAfterRemoval);
  });

  it("keeps attachment actions on a message nobody may change", () => {
    const html = render({
      message: message({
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
              state: "not_downloaded",
            },
          ],
        },
      }),
    });
    expect(byRole(html, "button", "Download")).not.toBeNull();
  });

  it("says why a message has no text instead of showing it empty", () => {
    expect(render({ message: message({ content: { kind: "keyPending" } }) })).toContain(
      "Waiting to unlock this message",
    );
    expect(render({ message: message({ content: { kind: "deleted" } }) })).toContain("Message deleted");
  });
});

describe("a locked message's (?) (#168: one per run)", () => {
  const LOCKED = message({ content: { kind: "keyPending" } });

  it("puts the info tip on the run's first row, with its note", () => {
    const html = render({ message: LOCKED, keyPendingTip: true });
    expect(byRole(html, "button", "About locked messages")).not.toBeNull();
    expect(hasPart(html, "info-tip", "trigger")).toBe(true);
    // The note opens on hover or focus, so static markup holds the trigger; the tip carries the copy.
    const noted = elementsWhere(
      keyPendingInfoTip(enCatalog.scopedSpaces),
      (element) => element.props.children === enCatalog.scopedSpaces.keyPendingTipNote,
    );
    expect(noted).toHaveLength(1);
  });

  it("gives the rest of the run no tip", () => {
    const html = render({ message: LOCKED, keyPendingTip: false });
    expect(byRole(html, "button", "About locked messages")).toBeNull();
    expect(hasPart(html, "info-tip", "trigger")).toBe(false);
  });

  it("ignores the flag on content that is not locked", () => {
    const html = render({ keyPendingTip: true });
    expect(hasPart(html, "info-tip", "trigger")).toBe(false);
  });

  it("speaks Turkish", () => {
    const html = render({ message: LOCKED, keyPendingTip: true }, "tr");
    expect(byRole(html, "button", "Kilitli mesajlar hakk\u0131nda")).not.toBeNull();
  });
});

describe("ScopedMessageRow delivery (decision 57: never a claim of reading)", () => {
  it("marks a sent message Sent", () => {
    const html = render({ message: message({ authorAccountId: LOCAL_ACCOUNT_ID, delivery: "sent" }) });
    expect(html).toContain('data-scope="delivery-tick"');
    expect(html).toContain('data-state="sent"');
    expect(html).toContain('aria-label="Sent"');
  });

  it("marks a delivered message Delivered, to a device of another person", () => {
    const html = render({ message: message({ authorAccountId: LOCAL_ACCOUNT_ID, delivery: "delivered" }) });
    expect(html).toContain('data-state="delivered"');
    expect(html).toContain('aria-label="Delivered"');
    expect(html).toContain("Delivered to a device of another person");
  });

  it("gives another account's message no tick", () => {
    expect(render()).not.toContain('data-scope="delivery-tick"');
  });

  it("speaks Turkish", () => {
    const html = render({ message: message({ authorAccountId: LOCAL_ACCOUNT_ID, delivery: "sent" }) }, "tr");
    expect(byRole(html, "button", "Mesaj\u0131 d\u00fczenle")).not.toBeNull();
  });
});

describe("ScopedMessageRow reactions and pins (S42d)", () => {
  const FIRE = String.fromCodePoint(0x1f525);
  const HEART = String.fromCodePoint(0x2764);
  const reacted = message({
    reactions: [
      { emoji: FIRE, count: 2, reactedByMe: true },
      { emoji: HEART, count: 1, reactedByMe: false },
    ],
  });

  it("shows each chip with its count, the reader's own pressed, in the backend's order", () => {
    const html = render({ message: reacted, canReact: true });
    const own = byRole(html, "button", `${FIRE} 2 reactions, including yours`);
    const other = byRole(html, "button", `${HEART} 1 reaction`);
    expect(own?.attrs["aria-pressed"]).toBe("true");
    expect(own?.attrs["data-mine"]).toBe("");
    expect(other?.attrs["aria-pressed"]).toBe("false");
    expect(html.indexOf(`${FIRE} 2 reactions`)).toBeLessThan(html.indexOf(`${HEART} 1 reaction`));
    expect(byRole(html, "group", "Reactions")).not.toBeNull();
  });

  it("offers Add reaction in the toolbar and the bar only to a holder of add_reactions", () => {
    const html = render({ message: reacted, canReact: true });
    expect(html.match(/aria-label="Add reaction"/g)).toHaveLength(2);
    const without = render({ message: reacted, canReact: false });
    expect(without).not.toContain('aria-label="Add reaction"');
    const chip = byRole(without, "button", `${FIRE} 2 reactions, including yours`);
    expect(chip?.attrs["aria-disabled"]).toBe("true");
  });

  it("marks a pinned message and offers Pin or Unpin to a holder of pin_messages in the channel", () => {
    const pinned = render({ message: message({ pinned: true }), canPin: true });
    expect(hasPart(pinned, "message-row", "marker")).toBe(true);
    expect(pinned).toContain("Pinned");
    expect(byRole(pinned, "button", "Unpin message")).not.toBeNull();
    expect(byRole(render({ canPin: true }), "button", "Pin message")).not.toBeNull();
    expect(byRole(render(), "button", "Pin message")).toBeNull();
    // Deleting other people's messages is not the pin permission.
    expect(byRole(render({ canDeleteOthers: true }), "button", "Pin message")).toBeNull();
    expect(hasPart(render(), "message-row", "marker")).toBe(false);
  });

  it("gives a deleted message no chips, no marker and no reaction or pin action", () => {
    const html = render({
      message: message({ content: { kind: "deleted" }, reactions: [], pinned: false }),
      canReact: true,
      canDeleteOthers: true,
      canPin: true,
    });
    expect(hasPart(html, "reaction", "bar")).toBe(false);
    expect(html).not.toContain('aria-label="Add reaction"');
    expect(byRole(html, "button", "Pin message")).toBeNull();
  });

  it("speaks Turkish", () => {
    const html = render(
      { message: message({ ...reacted, pinned: true }), canReact: true, canPin: true },
      "tr",
    );
    expect(byRole(html, "button", `${FIRE} 2 tepki, seninki dahil`)).not.toBeNull();
    expect(byRole(html, "button", "Sabitlemeyi kald\u0131r")).not.toBeNull();
  });
});

type AnyElement = ReactElement<Record<string, unknown>>;

/** Every element under `node` (through its props, so slots like `reactions` count) that `match` accepts. */
function elementsWhere(node: ReactNode, match: (element: AnyElement) => boolean): AnyElement[] {
  if (Array.isArray(node)) return node.flatMap((child: ReactNode) => elementsWhere(child, match));
  if (!isValidElement<Record<string, unknown>>(node)) return [];
  const found = match(node) ? [node] : [];
  return [
    ...found,
    ...Object.values(node.props).flatMap((value) => elementsWhere(value as ReactNode, match)),
  ];
}

describe("a pending row (a send the queue still holds, MC3 finding F2)", () => {
  const row = pendingScopedMessage(
    {
      localId: "local-1",
      requestId: null,
      key: `${SPACE_ID}:${CHANNEL_ID}`,
      target: { spaceId: SPACE_ID, channelId: CHANNEL_ID },
      text: "on my way",
      createdAtMs: 1_700_000_000_000,
    },
    LOCAL_ACCOUNT_ID,
  );

  function renderPending(status: SendStatus): string {
    return renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        {pendingMessageRow(
          "local-1",
          row,
          status,
          { label: "12:00", dateTime: "2023-11-14T22:13:20.000Z" },
          enCatalog.scopedSpaces,
          {
            composer: enCatalog.composer,
            body: { text: "on my way", body: undefined, embeds: undefined, mentionsReader: false },
            reply: undefined,
            discard: () => undefined,
          },
        )}
      </I18nProvider>,
    );
  }

  it("shows the text at once, dimmed, with the sending tick and no actions", () => {
    const html = renderPending({ state: "sending", errorCode: null, confirmationId: null });
    expect(html).toContain("on my way");
    expect(html).toContain('data-pending="sending"');
    expect(html).toContain("Sending");
    expect(hasPart(html, "message-row", "toolbar")).toBe(false);
    expect(byRole(html, "button", "Retry")).toBeNull();
  });

  it("says a queued message waits", () => {
    expect(renderPending({ state: "queued", errorCode: null, confirmationId: null })).toContain(
      "Waiting to send",
    );
  });

  it("keeps a failed message with its reason, Retry and Discard", () => {
    const html = renderPending({ state: "failed", errorCode: "scoped_network_unavailable", confirmationId: null });
    expect(html).toContain('data-pending="failed"');
    expect(html).toContain("Couldn&#x27;t send. The network is unavailable right now.");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(byRole(html, "button", "Discard")).not.toBeNull();
  });

  it("asks before treating an unverified #name as visible text on Retry", async () => {
    const status: SendStatus = { state: "failed", errorCode: "scoped_channel_unverified", confirmationId: null };
    const previous = scopedSendQueue.store.getState().status;
    scopedSendQueue.store.setState({ status: { "local-1": status } });
    const retry = vi.spyOn(scopedSendQueue, "retry").mockImplementation(() => {});
    try {
      const element = pendingMessageRow("local-1", row, status, { label: "", dateTime: "" }, enCatalog.scopedSpaces, {
        composer: enCatalog.composer, reply: undefined, discard: () => {},
        body: { text: "on my way", body: undefined, embeds: undefined, mentionsReader: false },
      });
      const click = elementsWhere(element, button => button.props.children === "Retry")[0]!.props.onClick as () => void;
      click();
      expect(retry).not.toHaveBeenCalled();
      expect(confirmQueue.head()?.request.description).toContain("visible");
      confirmQueue.settle(confirmQueue.head()!.id, { status: "cancelled" });
      await Promise.resolve();
      expect(retry).not.toHaveBeenCalled();
      click();
      confirmQueue.settle(confirmQueue.head()!.id, { status: "confirmed" });
      await Promise.resolve();
      expect(retry).toHaveBeenCalledWith("local-1", "scoped_channel_unverified");
    } finally {
      retry.mockRestore();
      scopedSendQueue.store.setState({ status: previous });
      confirmQueue.drain();
    }
  });

  it("is keyed and drawn like the confirmed row it becomes (the same row element)", () => {
    const pendingHtml = renderPending({ state: "sent", errorCode: null, confirmationId: "m".repeat(64) });
    expect(pendingHtml).toContain('data-scope="message-row" data-part="row"');
    expect(pendingHtml).toContain('data-key="local-1"');
  });

  it("hands Discard to the caller's question instead of dropping the message itself", () => {
    const discard = vi.fn();
    const element = pendingMessageRow(
      "local-1",
      row,
      { state: "failed", errorCode: "scoped_network_unavailable", confirmationId: null },
      { label: "12:00", dateTime: "2023-11-14T22:13:20.000Z" },
      enCatalog.scopedSpaces,
      {
        composer: enCatalog.composer,
            body: { text: "on my way", body: undefined, embeds: undefined, mentionsReader: false },
        reply: undefined,
        discard,
      },
    );
    const buttons = elementsWhere(element, (found) => found.props.children === "Discard");
    expect(buttons).toHaveLength(1);
    (buttons[0]?.props.onClick as () => void)();
    expect(discard).toHaveBeenCalledTimes(1);
  });
});

describe("ScopedMessageRow text (test round 1, wave 4)", () => {
  const SELF = "Selin";
  const PEOPLE: People = { names: [SELF, "Mira"], selfNames: [SELF] };
  const INVITE = `yapinvite1:${"A".repeat(40)}`;

  const withText = (text: string | null, overrides: Partial<ScopedMessage> = {},
    attachments: ScopedAvailableAttachment[] = []) =>
    message({ content: { kind: "available", text, attachments }, ...overrides });

  function all(html: string, match: (node: MarkupNode) => boolean): MarkupNode[] {
    const found: MarkupNode[] = [];
    const visit = (node: MarkupNode) => {
      if (node.tag !== "#text" && match(node)) found.push(node);
      for (const child of node.children) visit(child);
    };
    visit(parseMarkup(html));
    return found;
  }
  const part = (html: string, scope: string, name: string) =>
    all(html, (node) => node.attrs["data-scope"] === scope && node.attrs["data-part"] === name);
  const row = (html: string) => part(html, "message-row", "row")[0]!;

  const reply = (patch: Partial<NonNullable<ScopedMessage["replyTo"]>> = {}) => ({
    targetOperationId: "t".repeat(64),
    state: "available" as const,
    authorAccountId: AUTHOR_ACCOUNT_ID,
    authorDisplayName: "Mira",
    excerpt: "the plan is **set**",
    hasAttachments: false,
    mentionsReader: false,
    ...patch,
  });
  const naming = {
    localAccountId: LOCAL_ACCOUNT_ID,
    localName: null,
    youLabel: "You",
    contacts: [],
    memberNames: new Map([[AUTHOR_ACCOUNT_ID, "Mira"]]),
  };

  describe("the text", () => {
    it("is drawn as markup, and stays plain text selectable in one body", () => {
      const html = render({ message: withText("**bold** and `code`") });
      expect(part(html, "message-markup", "bold")).toHaveLength(1);
      expect(part(html, "message-markup", "code")).toHaveLength(1);
      const [body] = part(html, "message-row", "body");
      expect(body?.attrs["data-selectable"]).toBeDefined();
      expect(textContent(body!)).toBe("bold and code");
    });

    it("draws an address as a link that asks before it opens", () => {
      const html = render({ message: withText("see https://example.com/a") });
      const [link] = part(html, "message-markup", "link");
      expect(link?.tag).toBe("a");
      expect(link?.attrs["href"]).toBe("https://example.com/a");
      expect(link?.attrs["rel"]).toContain("noopener");
    });

    it("never turns hostile text into markup of the page", () => {
      const html = render({ message: withText("<img src=x onerror=alert(1)> <script>x</script>") });
      expect(html).not.toContain("<img src=x");
      expect(html).not.toContain("<script>x");
    });

    it("draws a message that is one Space link as its card alone", () => {
      const html = render({ message: withText(INVITE) });
      expect(part(html, "messages-invite", "root")).toHaveLength(1);
      expect(part(html, "message-row", "body")).toHaveLength(0);
    });

    it("draws embeds under the text, before the files", () => {
      const html = render({ message: withText("look https://youtu.be/dQw4w9WgXcQ") });
      const [embeds] = part(html, "message-row", "embeds");
      expect(part(html, "link-embed", "root")[0]?.attrs["data-kind"]).toBe("youtube");
      expect(embeds?.children.length).toBe(1);
      expect(html.indexOf('data-part="body"')).toBeLessThan(html.indexOf('data-part="embeds"'));
    });

    // A caption's link gets the preview a text-only message's link gets, sent or received, and
    // the caption sits above the files in the same row, the files' names inside their own tiles.
    it.each([AUTHOR_ACCOUNT_ID, LOCAL_ACCOUNT_ID])(
      "previews a caption's links and keeps the caption above the files (author %#)",
      (author) => {
        const caption = "ferry https://x.com/jack and https://www.youtube.com/watch?v=dQw4w9WgXcQ";
        const kinds = (html: string) =>
          part(html, "link-embed", "root").map((node) => node.attrs["data-kind"]);
        const textOnly = render({ message: withText(caption, { authorAccountId: author }) });
        const withFiles = render({
          message: message({
            authorAccountId: author,
            content: {
              kind: "available",
              text: caption,
              attachments: ["photo.png", "route.pdf"].map((fileName, index) => ({
                originOperationId: String(index + 1).repeat(64),
                fileName,
                mediaType: fileName.endsWith(".png") ? "image/png" : "application/pdf",
                ciphertextBytes: 2_100,
                plaintextBytes: 2_000,
                state: "available" as const,
              })),
            },
          }),
        });
        expect(kinds(textOnly)).toEqual(["youtube"]);
        expect(kinds(withFiles)).toEqual(kinds(textOnly));
        expect(part(withFiles, "message-row", "body")).toHaveLength(1);
        const body = withFiles.indexOf('data-scope="message-row" data-part="body"');
        const embeds = withFiles.indexOf('data-scope="message-row" data-part="embeds"');
        const files = withFiles.indexOf('data-scope="message-row" data-part="attachments"');
        expect(body).toBeGreaterThan(-1);
        expect(body).toBeLessThan(embeds);
        expect(embeds).toBeLessThan(files);
        expect(withFiles.indexOf("photo.png")).toBeGreaterThan(files);
        expect(withFiles.indexOf("route.pdf")).toBeGreaterThan(files);
      },
    );
  });

  describe("the sender's embedded link preview", () => {
    const THUMBNAIL = {
      originOperationId: "t".repeat(64),
      fileName: "link-preview.jpg",
      mediaType: "image/jpeg",
      ciphertextBytes: 100,
      plaintextBytes: 90,
      state: "available" as const,
    };
    const PHOTO = { ...THUMBNAIL, originOperationId: "p".repeat(64), fileName: "photo.png",
      mediaType: "image/png" };
    const previewed = (text: string, linkPreview: ScopedMessage["linkPreview"],
      attachments = [THUMBNAIL]) =>
      withText(text, { linkPreview }, attachments);
    const card = (html: string) =>
      part(html, "link-embed", "root").filter((node) => node.attrs["data-kind"] === "link");

    it("draws a card for a link of the text, with its picture inside and not again below", () => {
      const html = render({
        message: previewed("read https://example.com/story", {
          url: "https://example.com/story", title: "A story", thumbnail: 0,
        }),
      });
      expect(card(html)).toHaveLength(1);
      expect(textContent(part(html, "link-embed", "title")[0]!)).toBe("A story");
      expect(part(html, "link-embed", "thumbnail")[0]?.children.length).toBe(1);
      expect(part(html, "message-row", "attachments")[0]?.children).toHaveLength(0);
      expect(html.match(/aria-label="Preview link-preview\.jpg"/gu)).toHaveLength(1);
    });

    it("keeps the message's other files below, without the picture", () => {
      const html = render({
        message: previewed("https://example.com/story", { url: "https://example.com/story", thumbnail: 1 },
          [PHOTO, THUMBNAIL]),
      });
      expect(card(html)).toHaveLength(1);
      const [files] = part(html, "message-row", "attachments");
      expect(textContent(files!)).toContain("photo");
      expect(textContent(files!)).not.toContain("link-preview");
      expect(html.match(/aria-label="Preview link-preview\.jpg"/gu)).toHaveLength(1);
      const payload = vi.mocked(forwardPayload).mock.results.at(-1)!.value as ReturnType<typeof forwardPayload>;
      expect(payload?.files.map((entry) => entry.fileName)).toEqual(["photo.png"]);
    });

    it("lists an orphan picture of a dropped preview as a normal file, like any real file of that name", () => {
      // MEDIA-M2 part A: no hiding rule; an undownloaded preview picture is just a file.
      const html = render({ message: previewed("an edit removed the link", undefined) });
      expect(card(html)).toHaveLength(0);
      expect(part(html, "message-row", "attachments")[0]?.children).toHaveLength(1);
      expect(html).toContain("link-preview.jpg");
      const other = render({
        message: previewed("files", undefined, [{ ...THUMBNAIL, mediaType: "image/png" }]),
      });
      expect(other).toContain("link-preview.jpg");
    });

    it("draws no card for an address the text does not link, and still hides the picture file", () => {
      const html = render({
        message: previewed("no such link https://example.com/other", {
          url: "https://example.com/story", title: "A story", thumbnail: 0,
        }),
      });
      expect(card(html)).toHaveLength(0);
      expect(part(html, "message-row", "attachments")[0]?.children).toHaveLength(0);
      expect(html).not.toContain("link-preview.jpg");
    });
  });

  describe("a mention (T22)", () => {
    it("draws the reader's name as a pill and tints the row", () => {
      const html = render({ message: withText(`hi @${SELF}`) }, "en", PEOPLE);
      const [pill] = part(html, "message-markup", "mention");
      expect(textContent(pill!)).toBe(`@${SELF}`);
      expect(pill?.attrs["data-self"]).toBeDefined();
      expect(row(html).attrs["data-mentioned"]).toBeDefined();
    });

    it("draws another member's name as a pill without tinting the row", () => {
      const html = render({ message: withText("hi @Mira") }, "en", PEOPLE);
      const [pill] = part(html, "message-markup", "mention");
      expect(pill?.attrs["data-self"]).toBeUndefined();
      expect(row(html).attrs["data-mentioned"]).toBeUndefined();
    });

    it("does not tint the reader's own message, whatever it says", () => {
      const html = render(
        { message: withText(`note to @${SELF}`, { authorAccountId: LOCAL_ACCOUNT_ID }) },
        "en",
        PEOPLE,
      );
      expect(part(html, "message-markup", "mention")).toHaveLength(1);
      expect(row(html).attrs["data-mentioned"]).toBeUndefined();
    });

    it("tints a reply to the reader's message, with no name in it", () => {
      const html = render(
        { message: withText("agreed", { replyTo: reply({ mentionsReader: true }) }), naming },
        "en",
        PEOPLE,
      );
      expect(part(html, "message-markup", "mention")).toHaveLength(0);
      expect(row(html).attrs["data-mentioned"]).toBeDefined();
    });

    it("leaves a name nobody has as plain text", () => {
      const html = render({ message: withText("hi @Nobody") }, "en", PEOPLE);
      expect(part(html, "message-markup", "mention")).toHaveLength(0);
      expect(row(html).attrs["data-mentioned"]).toBeUndefined();
    });
  });

  describe("the quote above a reply (T20)", () => {
    it("shows the author and the first line, without its marks, above the text", () => {
      const html = render({ message: withText("agreed", { replyTo: reply() }), naming });
      expect(textContent(part(html, "reply-quote", "name")[0]!)).toBe("Mira");
      expect(textContent(part(html, "reply-quote", "excerpt")[0]!)).toBe("the plan is set");
      expect(html.indexOf('data-scope="reply-quote"')).toBeLessThan(html.indexOf('data-part="body"'));
    });

    it("goes to the original when the Space scene provides the jump", () => {
      const html = render({ message: withText("agreed", { replyTo: reply() }), naming }, "en", NOBODY, () =>
        Promise.resolve("loaded"),
      );
      expect(byRole(html, "button", "Reply to Mira: the plan is set. Go to the message.")).not.toBeNull();
    });

    it("cannot go to an original that is deleted or not held, whatever the scene provides", () => {
      for (const state of ["deleted", "missing"] as const) {
        const html = render(
          { message: withText("agreed", { replyTo: reply({ state }) }), naming },
          "en",
          NOBODY,
          () => Promise.resolve("loaded"),
        );
        expect(byRole(html, "button", "Reply to Mira: the plan is set. Go to the message."), state).toBeNull();
      }
    });

    it("shows the note, not a button, when the original was deleted", () => {
      const html = render({ message: withText("agreed", { replyTo: reply({ state: "deleted" }) }), naming });
      expect(textContent(part(html, "reply-quote", "note")[0]!)).toBe("Original message was deleted");
      expect(part(html, "reply-quote", "root")[0]?.tag).toBe("div");
    });

    it("shows the note when this device does not hold the original", () => {
      const html = render({ message: withText("agreed", { replyTo: reply({ state: "missing" }) }), naming });
      expect(textContent(part(html, "reply-quote", "note")[0]!)).toBe("Original message unavailable");
    });

    it("has no quote on a message that was itself deleted", () => {
      const html = render({ message: message({ content: { kind: "deleted" }, replyTo: reply() }), naming });
      expect(part(html, "reply-quote", "root")).toHaveLength(0);
    });

    it("only reads outside a Space scene, which alone can jump", () => {
      const html = render({ message: withText("agreed", { replyTo: reply() }), naming });
      expect(part(html, "reply-quote", "root")[0]?.attrs["data-actionable"]).toBeUndefined();
    });

    it("speaks Turkish", () => {
      const html = render(
        { message: withText("agreed", { replyTo: reply({ state: "missing" }) }), naming },
        "tr",
      );
      expect(textContent(part(html, "reply-quote", "note")[0]!)).toBe("As\u{131}l mesaj kullan\u{131}lam\u{131}yor");
    });
  });
});

// Review M1: a sticker that does not preview falls back to its ordinary
// attachment card, never an empty row; the sticker view gets that card.
describe("a sticker row's fallback", () => {
  it("hands the sticker view the attachment card it shows on failure", async () => {
    const { rowContent } = await import("./ScopedMessageRow");
    const attachment = {
      originOperationId: "f".repeat(64),
      fileName: "report.zip",
      mediaType: "image/webp",
      ciphertextBytes: 400,
      plaintextBytes: 300,
      state: "available" as const,
    };
    const sticker = message({
      content: {
        kind: "available", text: null, attachments: [attachment], gif: null, gifInvalid: false,
        sticker: { title: "", width: 64, height: 64, stickerId: "e".repeat(64), packItem: null, pack: null },
      },
    });
    const card = <span>attachment card</span>;
    const renderSticker = vi.fn((_attachment: unknown, fallback: unknown) => fallback as ReactNode);
    const content = rowContent(
      sticker,
      enCatalog.scopedSpaces,
      () => card,
      { text: null, body: undefined, embeds: undefined } as never,
      undefined,
      renderSticker,
    );
    expect(renderSticker.mock.calls[0]?.[1]).toBe(card);
    expect(content.kind === "available" ? content.embeds : null).toBe(card);
  });
});

describe("forwarding a Space message with a video", () => {
  it("leaves the video's poster out, and does not wait for it", () => {
    const file = (id: string, fileName: string, mediaType: string, state: ScopedAvailableAttachment["state"]): ScopedAvailableAttachment =>
      ({ originOperationId: id.repeat(64), fileName, mediaType, ciphertextBytes: 100, plaintextBytes: 90, state });
    render({ message: message({ videoPosters: [{ video: 0, poster: 1 }], content: { kind: "available", text: "clip", attachments: [
      file("1", "clip.mp4", "video/mp4", "available"), file("2", "poster.jpg", "image/jpeg", "pending"),
      file("3", "beach.png", "image/png", "available")] } }) });
    const payload = vi.mocked(forwardPayload).mock.results.at(-1)!.value as ReturnType<typeof forwardPayload>;
    expect(payload?.files.map((entry) => entry.fileName)).toEqual(["clip.mp4", "beach.png"]);
  });
});
