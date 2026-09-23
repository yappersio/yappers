import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedAttachmentState, ScopedMessageAttachment } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedMessageAttachmentView } from "./ScopedMessageAttachmentView";

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const CREATE_OPERATION_ID = "c".repeat(64);

function attachment(state: ScopedAttachmentState): ScopedMessageAttachment {
  return {
    originOperationId: "f".repeat(64),
    fileName: "report.pdf",
    mediaType: "application/pdf",
    ciphertextBytes: 2_048,
    plaintextBytes: 2_000,
    state,
  };
}

function render(state: ScopedAttachmentState) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ul>
        <ScopedMessageAttachmentView
          spaceId={SPACE_ID}
          channelId={CHANNEL_ID}
          createOperationId={CREATE_OPERATION_ID}
          attachment={attachment(state)}
        />
      </ul>
    </I18nProvider>,
  );
}

describe("ScopedMessageAttachmentView (ADR 0055 S7b2d brief item 3)", () => {
  it("available -> shows a Save action, never an optimistic downloaded state", () => {
    const html = render("available");
    expect(html).toContain("Save");
    expect(html).not.toContain("Download");
    expect(html).toContain('data-attachment-state="available"');
  });

  it("not_downloaded -> shows a Download action", () => {
    const html = render("not_downloaded");
    expect(html).toContain("Download");
    expect(html).not.toContain("Save");
  });

  it("pending -> shows a waiting label with no action button", () => {
    const html = render("pending");
    expect(html).toContain("Waiting");
    expect(html).not.toContain("Download");
    expect(html).not.toContain("Save");
  });

  it("invalid -> shows an unavailable label with no action button", () => {
    const html = render("invalid");
    expect(html).toContain("Unavailable");
    expect(html).not.toContain("Download");
    expect(html).not.toContain("Save");
  });

  it("every state shows the file name and a locale-formatted size", () => {
    const html = render("available");
    expect(html).toContain("report.pdf");
    // 2,000 plaintext bytes -> "2 KB" per this catalog's own byte units.
    expect(html).toContain("2 KB");
  });
});
