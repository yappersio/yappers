import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { byRole, hasPart } from "../../../test/markup";

import {
  SharedFileItem,
  SharedLinkItem,
  type SharedFileItemProps,
  type SharedFileState,
} from "./SharedItems";

const show = { label: "Show report.pdf in the chat", busy: false, onShow: vi.fn() };

function file(overrides: Partial<SharedFileItemProps> = {}): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <SharedFileItem
        layout="row"
        fileName="report.pdf"
        mediaType="application/pdf"
        meta={"PDF \u{b7} 2 KB"}
        detail={{ who: "Kenji", when: "Jul 24, 2026" }}
        state="available"
        stateLabel="On this device"
        reason={null}
        primaryLabel="Open report.pdf"
        onPrimary={() => undefined}
        save={null}
        show={show}
        jumpNote={null}
        {...overrides}
      />
    </I18nProvider>,
  );
}

describe("SharedFileItem (test round 1, T23)", () => {
  it("keeps the media thumbnail in the glyph slot and retains the isolated full file name", () => {
    const name = "a-very-long-file-name-that-needs-room-for-its-extension.png";
    const html = file({ layout: "tile", fileName: name, mediaType: "image/png", primaryLabel: `Open ${name}`,
      thumbnail: <span data-scope="attachment-thumbnail" data-part="root">picture</span> });
    expect(html).toContain('data-scope="attachment-thumbnail"');
    expect(hasPart(html, "file-name", "full")).toBe(true);
    expect(html).toContain('dir="ltr"');
    expect(html).toContain(".png");
    expect(byRole(html, "button", `Open ${name}`)).not.toBeNull();
  });
  it("is one main button beside its own actions, never inside it", () => {
    const html = file({ save: { label: "Save report.pdf", busy: false, onSave: () => undefined } });
    expect(byRole(html, "button", "Open report.pdf")).not.toBeNull();
    expect(byRole(html, "button", "Save report.pdf")).not.toBeNull();
    expect(byRole(html, "button", "Show report.pdf in the chat")).not.toBeNull();
    // The actions are siblings of the main button, so a click on one never opens the file.
    const start = html.indexOf('data-part="primary"');
    const main = html.slice(start, html.indexOf("</button>", start));
    expect(main).not.toContain("<button");
  });

  it("shows the name, its facts, who shared it and when", () => {
    const html = file();
    expect(html).toContain("report.pdf");
    expect(html).toContain("PDF \u{b7} 2 KB");
    expect(html).toContain("Kenji");
    expect(html).toContain("Jul 24, 2026");
  });

  it("says a fetch is running, and does not let another start", () => {
    const html = file({
      state: "downloading",
      stateLabel: "Downloading\u{2026}",
      primaryLabel: "Download report.pdf",
    });
    const main = byRole(html, "button", "Download report.pdf");
    expect(main?.attrs["aria-disabled"]).toBe("true");
    expect(main?.attrs["aria-busy"]).toBe("true");
    expect(html).toContain('data-state="downloading"');
  });

  it("lets a file that is not on the device be fetched, and one that failed be tried again, with the reason", () => {
    for (const state of ["downloadable", "failed"] as SharedFileState[]) {
      const html = file({
        state,
        primaryLabel: "Download report.pdf",
        reason: state === "failed" ? "The sender's device is offline; try again later." : null,
      });
      expect(byRole(html, "button", "Download report.pdf")?.attrs["aria-disabled"], state).toBeUndefined();
      expect(html.includes("try again later"), state).toBe(state === "failed");
    }
  });

  it("gives a file that cannot be fetched or that is still coming no action", () => {
    for (const state of ["unavailable", "waiting"] as SharedFileState[]) {
      const html = file({ state, primaryLabel: "Download report.pdf" });
      expect(byRole(html, "button", "Download report.pdf")?.attrs["aria-disabled"], state).toBe("true");
    }
  });

  it("tries a waiting file when pressed, where the owner can", () => {
    const html = file({ state: "waiting", stateLabel: "Waiting for Hiroto", triesWaiting: true, primaryLabel: "Download report.pdf" });
    expect(byRole(html, "button", "Download report.pdf")?.attrs["aria-disabled"]).toBeUndefined();
    expect(html).toContain("Waiting for Hiroto");
  });

  it("marks the show in chat that is being found as busy, and says where a message could not be found", () => {
    const busy = file({ show: { ...show, busy: true } });
    expect(byRole(busy, "button", "Show report.pdf in the chat")?.attrs["aria-busy"]).toBe("true");
    const missing = file({ jumpNote: { text: "That message is no longer here.", action: null } });
    expect(missing).toContain("That message is no longer here.");
    const further = file({
      jumpNote: {
        text: "That message is further back.",
        action: { label: "Keep loading", onAction: () => undefined },
      },
    });
    expect(byRole(further, "button", "Keep loading")).not.toBeNull();
  });

  it("draws Media as a tile", () => {
    expect(file({ layout: "tile" })).toContain('data-layout="tile"');
  });
});

describe("SharedLinkItem", () => {
  function link(url: string): string {
    return renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <SharedLinkItem
          url={url}
          detail={{ who: "You", when: "Jul 24, 2026" }}
          primaryLabel={`Open link ${url}`}
          onPrimary={() => undefined}
          show={{ label: "Show in chat", busy: false, onShow: () => undefined }}
          jumpNote={null}
        />
      </I18nProvider>,
    );
  }

  it("shows the host first and the rest of the address under it", () => {
    const html = link("https://docs.example.com/guide/a?x=1#top");
    expect(html).toContain("docs.example.com");
    expect(html).toContain("/guide/a?x=1#top");
    expect(byRole(html, "button", "Open link https://docs.example.com/guide/a?x=1#top")).not.toBeNull();
  });

  it("shows a bare host without a second line", () => {
    const html = link("https://example.com/");
    expect(html).toContain("example.com");
    expect(html).not.toContain('data-part="address"');
  });
});
