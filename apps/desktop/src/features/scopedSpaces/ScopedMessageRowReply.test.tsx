import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import { ScopedMessageRow, type ScopedMessageRowProps } from "./ScopedMessageRow";
import { scopedTimeFormat } from "./scopedTimelineAdapter";

// Whether a composer takes replies for the row's channel is the store's state, which a server
// render does not read: it is set here.
const composer = vi.hoisted(() => ({ takesReplies: true }));
vi.mock("../composer/replyStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../composer/replyStore")>()),
  useCanReply: () => composer.takesReplies,
}));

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

function render(props: Partial<ScopedMessageRowProps> = {}, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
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
      </I18nProvider>
    </MemoryRouter>,
  );
}

describe("ScopedMessageRow Reply (test round 1, T20)", () => {
  beforeEach(() => {
    composer.takesReplies = true;
  });

  it("offers Reply in the toolbar of another person's message", () => {
    const html = render();
    expect(byRole(html, "toolbar", "Message actions")).not.toBeNull();
    expect(byRole(html, "button", "Reply")).not.toBeNull();
  });

  it("offers Reply on the reader's own message too, beside Edit", () => {
    const html = render({ message: message({ authorAccountId: LOCAL_ACCOUNT_ID }) });
    expect(byRole(html, "button", "Reply")).not.toBeNull();
    expect(byRole(html, "button", "Edit message")).not.toBeNull();
  });

  it("offers no Reply where no composer takes replies (a channel the reader may not write in)", () => {
    composer.takesReplies = false;
    expect(byRole(render(), "button", "Reply")).toBeNull();
    // The reader's own message keeps its other actions.
    const own = render({ message: message({ authorAccountId: LOCAL_ACCOUNT_ID }) });
    expect(byRole(own, "button", "Reply")).toBeNull();
    expect(byRole(own, "button", "Delete message")).not.toBeNull();
  });

  it("offers no Reply on a message that was deleted or cannot be read yet", () => {
    for (const content of [{ kind: "deleted" }, { kind: "keyPending" }, { kind: "malformed" }] as const) {
      const html = render({ message: message({ content }), canDeleteOthers: true });
      expect(byRole(html, "button", "Reply"), content.kind).toBeNull();
    }
  });

  it("offers no Reply on a send the queue still holds", () => {
    const html = render({
      message: message({ authorAccountId: LOCAL_ACCOUNT_ID }),
      pendingId: "p".repeat(32),
    });
    expect(byRole(html, "button", "Reply")).toBeNull();
  });

  it("speaks Turkish", () => {
    expect(byRole(render({}, "tr"), "button", "Yanıtla")).not.toBeNull();
  });
});
