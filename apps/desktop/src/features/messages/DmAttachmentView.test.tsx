import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  previewDmAttachment,
  type DmAttachmentSnapshot,
  type DmAttachmentState,
} from "../../bridge/dmAttachmentsBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { previewFailure } from "../../shared/ui/viewer/previewContent";
import { byRole } from "../../test/markup";

import { useDmTransfer, type DmTransfer } from "./dmAttachmentStore";
import { DmAttachmentView, dmAttachmentNote, dmAttachmentViewerSource } from "./DmAttachmentView";
import { DmPendingFiles } from "./DmPendingFiles";

vi.mock("../../bridge/dmAttachmentsBridge", () => ({
  DM_FETCH_CANCELLED_CODE: "attachment_fetch_cancelled",
  previewDmAttachment: vi.fn(),
  dmFetchAttachment: vi.fn(),
  dmCancelAttachmentFetch: vi.fn(),
  dmCancelAttachmentWait: vi.fn(),
  dmExportAttachment: vi.fn(),
}));
vi.mock("./ConversationQueryAdapter", () => ({
  conversationQueryAdapter: { refreshNewest: vi.fn() },
}));
// A static render reads a store's initial state only, so the session's entry for the file is scripted.
vi.mock("./dmAttachmentStore", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./dmAttachmentStore")>()),
  useDmTransfer: vi.fn(),
}));

const ACCOUNT_ID = "a".repeat(64);
const PEER_ID = "b".repeat(64);
const DELIVERY_ID = "d".repeat(32);
const CONTENT_ID = "c".repeat(64);

function attachment(state: DmAttachmentState, failure: string | null = null): DmAttachmentSnapshot {
  return {
    contentId: CONTENT_ID,
    fileName: "report.pdf",
    mediaType: "application/pdf",
    plaintextBytes: 2_000,
    state,
    failure,
    fetchCancelId: null,
  };
}

type Locale = "en" | "tr" | "de" | "es" | "fr" | "pt-BR";

function render(file: DmAttachmentSnapshot, locale: Locale = "en", received = true) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <DmAttachmentView
        accountId={ACCOUNT_ID}
        peerAccountId={PEER_ID}
        deliveryId={DELIVERY_ID}
        attachment={file}
        peerName="Hiroto"
        received={received}
      />
    </I18nProvider>,
  );
}

function session(entry: DmTransfer | undefined) {
  vi.mocked(useDmTransfer).mockReturnValue(entry);
}

it("offers Open on a local MOV even without a poster", () => {
  const html = render({ ...attachment("available"), fileName: "clip.mov", mediaType: "video/quicktime" });
  expect(byRole(html, "button", "Open")).not.toBeNull();
  expect(byRole(html, "button", "Download")).toBeNull();
  expect(html).not.toContain("<img");
});

beforeEach(() => {
  vi.mocked(previewDmAttachment).mockReset();
  session(undefined);
});

describe("DmAttachmentView (test round 1, T29h)", () => {
  it("a file this device holds shows Save and opens the viewer, and says it is saved offline", () => {
    const html = render(attachment("available"));
    expect(byRole(html, "button", "Save\u{2026}")).not.toBeNull();
    expect(byRole(html, "button", "Preview report.pdf")).not.toBeNull();
    expect(html).toContain("On device");
    expect(html).toContain('data-attachment-state="available"');
    expect(html).toContain("2 KB");
  });

  it("a file not downloaded yet shows Download and no open layer", () => {
    const html = render(attachment("not_downloaded"));
    expect(byRole(html, "button", "Download")).not.toBeNull();
    expect(html).not.toContain('data-part="open"');
    expect(html).not.toContain("On device");
  });

  it("a running download says so and offers to cancel it, with no download button", () => {
    const html = render(attachment("downloading"));
    const button = byRole(html, "button", "Cancel download");
    expect(button).not.toBeNull();
    expect(button?.attrs["aria-disabled"]).toBeUndefined();
    expect(byRole(html, "button", "Download")).toBeNull();
    expect(html).toContain("Downloading\u{2026}");
    expect(html).toContain('data-state="transferring"');
    expect(html).not.toContain('data-part="open"');
  });

  it("a waiting file says whose device it waits for, is tried when pressed and stops from the same box", () => {
    const waiting = { ...attachment("waiting"), wait: { receivedBytes: 0, retrying: false } };
    const html = render(waiting);
    expect(html).toContain("2 KB \u{b7} Waiting for Hiroto");
    expect(html).not.toContain("B/s");
    expect(html).toContain('data-state="transferring"');
    expect(byRole(html, "button", "Cancel download")).not.toBeNull();
    expect(byRole(html, "button", "Try again")).not.toBeNull();
    expect(byRole(html, "button", "Download")).toBeNull();
    expect(html).not.toContain('data-tone="danger"');
    // The reader's own file waits for another device of theirs.
    expect(render(waiting, "en", false)).toContain("Waiting for your other device");
    for (const [locale, line] of [
      ["tr", "Hiroto bekleniyor"], ["de", "Warte auf Hiroto"], ["es", "Esperando a Hiroto"],
      ["fr", "En attente de Hiroto"], ["pt-BR", "Esperando Hiroto"],
    ] as const) expect(render(waiting, locale)).toContain(line);
  });

  it("a cancelled download reads as not downloaded: Download again, with no failure", () => {
    session({ kind: "cancelled" });
    const html = render(attachment("downloading"));
    expect(byRole(html, "button", "Download")).not.toBeNull();
    expect(byRole(html, "button", "Cancel download")).toBeNull();
    expect(html).toContain('data-attachment-state="not_downloaded"');
    expect(html).not.toContain('data-tone="danger"');
  });

  it("a failed download names the reason in plain words and offers another try", () => {
    const html = render(attachment("failed", "dm_attachment_sender_unreachable"));
    expect(html).toContain("This file is unavailable from the sender&#x27;s devices right now.");
    expect(byRole(html, "button", "Try again")).not.toBeNull();
    expect(html).toContain('data-state="downloadable"');
  });

  it("a download that no try can clear offers none, and the card reads unavailable", () => {
    const html = render(attachment("failed", "dm_attachment_contact_unavailable"));
    expect(byRole(html, "button", "Try again")).toBeNull();
    expect(html).toContain("You can no longer exchange files with this person.");
    expect(html).toContain("Unavailable");
    expect(html).toContain('data-state="unavailable"');
  });

  it("shows what this session knows over a stale page: a download in progress, a finished one, a failed one", () => {
    session({ kind: "downloading" });
    expect(render(attachment("not_downloaded"))).toContain('data-attachment-state="downloading"');
    session({ kind: "available" });
    const done = render(attachment("not_downloaded"));
    expect(done).toContain('data-attachment-state="available"');
    expect(byRole(done, "button", "Preview report.pdf")).not.toBeNull();
    session({ kind: "failed", code: "dm_attachment_transfer_failed" });
    expect(render(attachment("not_downloaded"))).toContain("The download was interrupted.");
    expect(vi.mocked(useDmTransfer)).toHaveBeenCalledWith(
      { accountId: ACCOUNT_ID, peerAccountId: PEER_ID, deliveryId: DELIVERY_ID, contentId: CONTENT_ID },
      { fileName: "report.pdf", mediaType: "application/pdf", plaintextBytes: 2000 },
    );
  });

  it("speaks Turkish", () => {
    const html = render(attachment("failed", "dm_attachment_sender_unreachable"), "tr");
    expect(html).toContain("Dosya şu an gönderenin cihazlarından indirilemiyor.");
    expect(byRole(html, "button", "Tekrar dene")).not.toBeNull();
  });
});

describe("dmAttachmentViewerSource", () => {
  it("carries the file's facts and reads its plaintext through the preview command with the exact ids", async () => {
    const bytes = new Uint8Array([1, 2, 3]).buffer;
    vi.mocked(previewDmAttachment).mockResolvedValue(bytes);
    const source = dmAttachmentViewerSource(PEER_ID, DELIVERY_ID, attachment("available"));
    expect(source).toMatchObject({ fileName: "report.pdf", mediaType: "application/pdf", sizeBytes: 2_000 });
    expect(previewDmAttachment).not.toHaveBeenCalled();
    await expect(source.load()).resolves.toBe(bytes);
    expect(previewDmAttachment).toHaveBeenCalledWith(PEER_ID, DELIVERY_ID, CONTENT_ID);
  });

  it("hands the command's rejection on untouched, for the viewer to read its code", async () => {
    const refusal = { code: "dm_attachment_not_downloaded" };
    vi.mocked(previewDmAttachment).mockRejectedValue(refusal);
    const source = dmAttachmentViewerSource(PEER_ID, DELIVERY_ID, attachment("available"));
    await expect(source.load()).rejects.toBe(refusal);
  });

  it("gives the viewer the two refusals it tells apart: download it first, and too large (a huge file)", () => {
    expect(previewFailure({ code: "dm_attachment_not_downloaded" })).toBe("not_downloaded");
    expect(previewFailure({ code: "dm_attachment_preview_too_large" })).toBe("too_large");
    expect(previewFailure({ code: "dm_attachment_corrupt" })).toBe("failed");
  });
});

describe("dmAttachmentNote", () => {
  const text = { errorMessage: (code: string) => `reason of ${code}` };

  it("says nothing for a file at rest or downloading, and the reason for a failed one", () => {
    expect(dmAttachmentNote(attachment("available"), text)).toBeNull();
    expect(dmAttachmentNote(attachment("not_downloaded"), text)).toBeNull();
    expect(dmAttachmentNote(attachment("downloading"), text)).toBeNull();
    expect(dmAttachmentNote(attachment("failed", "dm_attachment_corrupt"), text)).toEqual({
      tone: "danger",
      text: "reason of dm_attachment_corrupt",
    });
  });
});

describe("DmPendingFiles", () => {
  const files = [
    { ...attachment("available"), contentId: "local-1:0", fileName: "a.pdf", plaintextBytes: 2_000 },
    { ...attachment("available"), contentId: "local-1:1", fileName: "b.png", mediaType: "image/png" },
  ];

  it("lists the files of a send in flight, each with a spinner where a received file has its action", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <DmPendingFiles files={files} failed={false} />
      </I18nProvider>,
    );
    expect(html).toContain("a.pdf");
    expect(html).toContain("b.png");
    expect(html).toContain('data-attachment-state="pending"');
    expect((html.match(/data-scope="spinner" data-part="root"/g) ?? []).length).toBe(2);
    expect(byRole(html, "group", "Files being sent")).not.toBeNull();
  });

  it("drops the spinners once the send failed: the row's own line says why", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <DmPendingFiles files={files} failed />
      </I18nProvider>,
    );
    expect(html).toContain('data-attachment-state="failed"');
    expect(html).not.toContain('data-scope="spinner"');
  });
});
