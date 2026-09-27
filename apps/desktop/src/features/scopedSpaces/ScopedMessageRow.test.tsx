import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";

import { ScopedMessageRow, type ScopedMessageRowProps } from "./ScopedMessageRow";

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
    ...overrides,
  };
}

function render(props: Partial<ScopedMessageRowProps> = {}, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <ScopedMessageRow
          spaceId={SPACE_ID}
          channelId={CHANNEL_ID}
          channelName="general"
          message={message()}
          localAccountId={LOCAL_ACCOUNT_ID}
          time={{ label: "12:00", dateTime: "2023-11-14T22:13:20.000Z" }}
          editing={false}
          highlighted={false}
          canDeleteOthers={false}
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

  it("drops the bidi override so the real extension shows, in its own direction", () => {
    const html = renderWithHostileAttachment();
    expect(html).not.toContain(RIGHT_TO_LEFT_OVERRIDE);
    expect(hasPart(html, "attachment-card", "name")).toBe(true);
    expect(html).toContain('dir="auto"');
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
      "Waiting for the decryption key",
    );
    expect(render({ message: message({ content: { kind: "deleted" } }) })).toContain("Message deleted");
  });
});

describe("ScopedMessageRow delivery (owner decision 57: never a claim of reading)", () => {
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

  it("marks a pinned message and offers Pin or Unpin to a holder of delete_others_messages", () => {
    const pinned = render({ message: message({ pinned: true }), canDeleteOthers: true });
    expect(hasPart(pinned, "message-row", "marker")).toBe(true);
    expect(pinned).toContain("Pinned");
    expect(byRole(pinned, "button", "Unpin message")).not.toBeNull();
    expect(byRole(render({ canDeleteOthers: true }), "button", "Pin message")).not.toBeNull();
    expect(byRole(render(), "button", "Pin message")).toBeNull();
    expect(hasPart(render(), "message-row", "marker")).toBe(false);
  });

  it("gives a deleted message no chips, no marker and no reaction or pin action", () => {
    const html = render({
      message: message({ content: { kind: "deleted" }, reactions: [], pinned: false }),
      canReact: true,
      canDeleteOthers: true,
    });
    expect(hasPart(html, "reaction", "bar")).toBe(false);
    expect(html).not.toContain('aria-label="Add reaction"');
    expect(byRole(html, "button", "Pin message")).toBeNull();
  });

  it("speaks Turkish", () => {
    const html = render(
      { message: message({ ...reacted, pinned: true }), canReact: true, canDeleteOthers: true },
      "tr",
    );
    expect(byRole(html, "button", `${FIRE} 2 tepki, seninki dahil`)).not.toBeNull();
    expect(byRole(html, "button", "Sabitlemeyi kald\u0131r")).not.toBeNull();
  });
});
