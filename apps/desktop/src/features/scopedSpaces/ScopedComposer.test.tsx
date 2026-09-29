import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";

import { ScopedComposer } from "./ScopedComposer";

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);

function render({ readOnly = false, editing = null }: { readOnly?: boolean; editing?: ScopedMessage | null } = {}) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedComposer
        spaceId={SPACE_ID}
        channelId={CHANNEL_ID}
        channelName="news"
        readOnly={readOnly}
        editing={editing}
        onEditLast={() => {}}
        onEditEnd={() => {}}
        securityNote={null}
      />
    </I18nProvider>,
  );
}

// Design-system 6.50 and 10.2, over P1E's HubComposer.
describe("ScopedComposer", () => {
  it("is a named multi-line input with attach and send", () => {
    const html = render();
    expect(byRole(html, "textbox", "Message #news")).not.toBeNull();
    expect(html).toContain("<textarea");
    expect(html).toContain('placeholder="Message #news"');
    expect(html).toMatch(/maxlength="4000"/i);
    expect(byRole(html, "button", "Attach files")).not.toBeNull();
    expect(byRole(html, "button", "Send")).not.toBeNull();
    expect(html).not.toContain("data-read-only");
  });

  it("keeps the typing line's room above the input, empty until someone types", () => {
    const html = render();
    expect(hasPart(html, "space-composer", "typing")).toBe(true);
    expect(hasPart(html, "typing-line", "root")).toBe(true);
    expect(byRole(html, "status")?.attrs["data-state"]).toBe("off");
    expect(html.indexOf('data-scope="typing-line"')).toBeLessThan(html.indexOf("<textarea"));
    // A read-only channel has no composer, so no line either.
    expect(hasPart(render({ readOnly: true }), "typing-line", "root")).toBe(false);
  });

  it("is replaced by its strip in a read-only channel (design-system 10.2)", () => {
    const html = render({ readOnly: true });
    expect(html).toContain("data-read-only");
    expect(html).toContain("You can read this channel but not post in it.");
    expect(html).not.toContain("<textarea");
    expect(byRole(html, "button", "Attach files")).toBeNull();
    expect(byRole(html, "button", "Send")).toBeNull();
  });

  it("opens the edit strip for the reader's own message", () => {
    const editing: ScopedMessage = {
      messageId: "m".repeat(64),
      createOperationId: "o".repeat(64),
      authorAccountId: "c".repeat(64),
      authorDeviceId: "e".repeat(64),
      createdAtMs: 1,
      edited: false,
      content: { kind: "available", text: "typo here", attachments: [] },
      delivery: "sent",
      reactions: [],
      pinned: false,
      blockedAuthor: false,
      replyTo: null,
    };
    const html = render({ editing });
    expect(html).toContain("Editing message");
    expect(byRole(html, "button", "Cancel edit")).not.toBeNull();
    expect(byRole(html, "button", "Attach files")).toBeNull();
    const deleted = render({ editing: { ...editing, content: { kind: "deleted" } } });
    expect(deleted).toContain("This message was deleted");
  });
});
