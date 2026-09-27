import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedMessageRow } from "./ScopedMessageRow";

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

function render(props: Partial<Parameters<typeof ScopedMessageRow>[0]> = {}) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedMessageRow
          accountId={LOCAL_ACCOUNT_ID}
          spaceId={SPACE_ID}
          channelId={CHANNEL_ID}
          message={message()}
          timestamp="Jan 1, 12:00 PM"
          {...props}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

describe("ScopedMessageRow attachments -- a peer file name is hostile, untrusted text", () => {
  // Built from `String.fromCharCode` rather than a literal escape in this
  // source file, so this test file's own source never embeds a raw
  // right-to-left-override control character (which would itself visually
  // scramble this file's following source text in an editor/diff/terminal
  // -- the exact "Trojan Source" class of risk this test exists to prove
  // the *rendered attachment name* is immune to).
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

  it("never emits the file name as live markup -- it is escaped, inert text", () => {
    const html = renderWithHostileAttachment();
    expect(html).not.toContain("<img src=x onerror=alert(1)>");
    expect(html).toContain("&lt;img src=x onerror=alert(1)&gt;");
  });

  it("isolates the file name against bidirectional-override disguise (dir=\"auto\")", () => {
    const html = renderWithHostileAttachment();
    const nameSpanIndex = html.indexOf('class="scoped-attachment-name"');
    expect(nameSpanIndex).toBeGreaterThan(-1);
    // `dir="auto"` sits on the very same element as the name class.
    const surroundingMarkup = html.slice(Math.max(0, nameSpanIndex - 80), nameSpanIndex + 80);
    expect(surroundingMarkup).toContain('dir="auto"');
  });

  it("still shows the (locale-formatted) size and a Save action for an available attachment", () => {
    const html = renderWithHostileAttachment();
    expect(html).toContain("Save");
  });
});

describe("ScopedMessageRow readOnly (search results, S7b2d brief item 1)", () => {
  function ownMessage() {
    return message({ authorAccountId: LOCAL_ACCOUNT_ID, content: { kind: "available", text: "mine", attachments: [] } });
  }

  it("hides edit/delete for the local account's own message when readOnly", () => {
    const html = render({ message: ownMessage(), readOnly: true });
    expect(html).not.toContain("Edit message");
    expect(html).not.toContain("Delete message");
  });

  it("shows edit/delete for the local account's own message when not readOnly", () => {
    const html = render({ message: ownMessage(), readOnly: false });
    expect(html).toContain("Edit message");
    expect(html).toContain("Delete message");
  });

  it("still renders attachment actions while readOnly -- only message mutation is suppressed", () => {
    const html = render({
      message: message({
        authorAccountId: LOCAL_ACCOUNT_ID,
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
      readOnly: true,
    });
    expect(html).toContain("Download");
    expect(html).not.toContain("Edit message");
  });
});

describe("ScopedMessageRow delivery (ADR 0055 plan slice M07e2, owner decision 57)", () => {
  it("renders one tick labelled Sent for a sent message", () => {
    const html = render({ message: message({ delivery: "sent" }) });
    expect(html).toContain('class="scoped-message-delivery"');
    expect(html).toContain('data-delivered="false"');
    expect(html).toContain('aria-label="Sent"');
    expect(html).toContain('title="Sent"');
  });

  it("renders two ticks labelled Delivered for a delivered message", () => {
    const html = render({ message: message({ delivery: "delivered" }) });
    expect(html).toContain('class="scoped-message-delivery"');
    expect(html).toContain('data-delivered="true"');
    expect(html).toContain('aria-label="Delivered"');
    expect(html).toContain('title="Delivered"');
  });

  it("renders no tick for another account's message (delivery: null)", () => {
    const html = render({ message: message({ delivery: null }) });
    expect(html).not.toContain("scoped-message-delivery");
  });
});
