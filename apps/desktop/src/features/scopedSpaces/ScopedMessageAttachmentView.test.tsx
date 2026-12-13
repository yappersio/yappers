import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { previewScopedAttachment } from "../../bridge/scopedAttachmentsBridge";
import type { ScopedAttachmentState, ScopedMessageAttachment } from "../../bridge/scopedMessageDto";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import { ScopedMessageAttachmentView, scopedAttachmentViewerSource } from "./ScopedMessageAttachmentView";

vi.mock("../../bridge/scopedAttachmentsBridge", () => ({
  previewScopedAttachment: vi.fn(),
  scopedFetchAttachment: vi.fn(),
  scopedExportAttachment: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const CREATE_OPERATION_ID = "c".repeat(64);

it("offers Open on a local MOV even without a poster", () => {
  const html = render("available", { fileName: "clip.mov", mediaType: "video/quicktime" });
  expect(byRole(html, "button", "Open")).not.toBeNull();
  expect(byRole(html, "button", "Download")).toBeNull();
  expect(html).not.toContain("<img");
});

beforeEach(() => {
  vi.mocked(previewScopedAttachment).mockReset();
});

function attachment(
  state: ScopedAttachmentState,
  overrides: Partial<ScopedMessageAttachment> = {},
): ScopedMessageAttachment {
  return {
    originOperationId: "f".repeat(64),
    fileName: "report.pdf",
    mediaType: "application/pdf",
    ciphertextBytes: 2_048,
    plaintextBytes: 2_000,
    state,
    ...overrides,
  };
}

function render(state: ScopedAttachmentState, overrides: Partial<ScopedMessageAttachment> = {}) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ul>
        <ScopedMessageAttachmentView
          accountId={"9".repeat(64)}
          spaceId={SPACE_ID}
          channelId={CHANNEL_ID}
          createOperationId={CREATE_OPERATION_ID}
          attachment={attachment(state, overrides)}
          channelName="general"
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

  it("waiting -> says how much is paused and offers a visible Retry", () => {
    const html = render("waiting", { wait: { receivedBytes: 1_024, retrying: false } });
    expect(html).toContain("Paused, 1 KB of 2 KB");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(html).toContain('data-attachment-state="waiting"');
  });

  it("waiting while retrying -> says Retrying and disables the action", () => {
    const html = render("waiting", { wait: { receivedBytes: 1_024, retrying: true } });
    expect(html).toContain("Retrying, 1 KB of 2 KB");
    const retrying = byRole(html, "button", "Retrying");
    expect(retrying).not.toBeNull();
    expect(retrying?.attrs["aria-disabled"]).toBe("true");
  });

  it("an unavailable video has no Play control until its bytes are here", () => {
    const waiting = render("waiting", { fileName: "clip.mp4", mediaType: "video/mp4",
      wait: { receivedBytes: 1_024, retrying: false } });
    expect(waiting).not.toContain('data-part="play"');
    const available = render("available", { fileName: "clip.mp4", mediaType: "video/mp4" });
    expect(available).toContain('data-part="play"');
  });
});

describe("ScopedMessageAttachmentView opens the viewer (test round 1, T4)", () => {
  it("available -> a named layer over the card opens the preview, beside the Save button", () => {
    const html = render("available");
    expect(byRole(html, "button", "Preview report.pdf")).not.toBeNull();
    expect(html).toContain('data-part="open"');
    expect(byRole(html, "button", "Save\u{2026}")).not.toBeNull();
  });

  it("only a downloaded file opens: the other states have no open layer", () => {
    for (const state of ["not_downloaded", "pending", "invalid"] as const) {
      const html = render(state);
      expect(html, state).not.toContain('data-part="open"');
      expect(byRole(html, "button", "Preview report.pdf"), state).toBeNull();
    }
  });

  it("mounts no viewer window until the card is opened", () => {
    expect(render("available")).not.toContain('data-scope="dialog"');
  });

  it("speaks Turkish", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="tr" systemLanguages={["tr"]}>
        <ScopedMessageAttachmentView
          accountId={"9".repeat(64)}
          spaceId={SPACE_ID}
          channelId={CHANNEL_ID}
          createOperationId={CREATE_OPERATION_ID}
          attachment={attachment("available")}
          channelName="general"
        />
      </I18nProvider>,
    );
    expect(byRole(html, "button", "report.pdf dosyas\u{131}n\u{131} \u{f6}nizle")).not.toBeNull();
  });
});

describe("scopedAttachmentViewerSource", () => {
  it("carries the file's facts and reads its plaintext through the preview command with the exact ids", async () => {
    const bytes = new Uint8Array([1, 2, 3]).buffer;
    vi.mocked(previewScopedAttachment).mockResolvedValue(bytes);
    const source = scopedAttachmentViewerSource(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, attachment("available"));
    expect(source).toMatchObject({ fileName: "report.pdf", mediaType: "application/pdf", sizeBytes: 2_000 });
    expect(previewScopedAttachment).not.toHaveBeenCalled();
    await expect(source.load()).resolves.toBe(bytes);
    expect(previewScopedAttachment).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, "f".repeat(64));
  });

  it("hands the command's rejection on untouched, for the viewer to read its code", async () => {
    const refusal = { code: "scoped_attachment_not_downloaded" };
    vi.mocked(previewScopedAttachment).mockRejectedValue(refusal);
    const source = scopedAttachmentViewerSource(SPACE_ID, CHANNEL_ID, CREATE_OPERATION_ID, attachment("available"));
    await expect(source.load()).rejects.toBe(refusal);
  });
});
