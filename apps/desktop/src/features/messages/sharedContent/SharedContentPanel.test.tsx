import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { createStore } from "zustand/vanilla";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { byRole, countRole, hasPart } from "../../../test/markup";

import { SharedContentPanel } from "./SharedContentPanel";
import {
  STALL_PAGES,
  type SharedContent,
  type SharedContentState,
  type SharedKindState,
} from "./sharedContentController";
import type { SharedContentKind, SharedRow } from "./sharedContentModel";

type Row = SharedRow<null>;

const row = (key: string, fileName = `${key}.pdf`): Row => ({
  kind: "file",
  key,
  createdAtMs: 1,
  fileName,
  mediaType: "application/pdf",
  sizeBytes: 10,
  origin: null,
});

const idle = (): SharedKindState<Row> => ({
  rows: [],
  cursor: null,
  status: "idle",
  errorCode: null,
  failedFirst: false, startPage: 0, readingPrevious: false,
  dry: 0,
});

/**
 * A panel state as a static render reads it: a store whose initial state is the scripted one, and
 * spies for the calls (a static render reads a store's initial state only).
 */
function scripted(
  active: SharedContentKind,
  kind: Partial<SharedKindState<Row>>,
  query = "",
): SharedContent<Row> {
  const state: SharedContentState<Row> = {
    active,
    query,
    kinds: {
      media: idle(),
      files: idle(),
      links: idle(),
      [active]: { ...idle(), ...kind },
    },
  };
  return {
    store: createStore<SharedContentState<Row>>()(() => state),
    select: vi.fn(),
    setQuery: vi.fn(),
    loadMore: vi.fn(), loadPrevious: vi.fn(),
    retry: vi.fn(),
    refreshNewest: vi.fn(),
  };
}

function render(
  content: SharedContent<Row>,
  scope: "dm" | "channel" = "dm",
  locale: "en" | "tr" = "en",
  hidden?: (entry: Row) => boolean,
  onBack: (() => void) | null = () => undefined,
) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <SharedContentPanel
        scope={scope}
        title="Shared with Kenji"
        content={content}
        hidden={hidden}
        renderRow={(entry, layout) => (
          <span data-testid="row" data-layout={layout}>
            {entry.key}
          </span>
        )}
        onBack={onBack ?? undefined}
      />
    </I18nProvider>,
  );
}

describe("SharedContentPanel (test round 1, T23)", () => {
  it("has a title, a Back button, a search field and the three tabs, the active one selected", () => {
    const html = render(scripted("files", { status: "ready", rows: [row("a")] }));
    expect(html).toContain("Shared with Kenji");
    expect(byRole(html, "button", "Back to profile")).not.toBeNull();
    const search = byRole(html, "searchbox", "Search file names");
    expect(search ?? byRole(html, "textbox", "Search file names")).not.toBeNull();
    expect(countRole(html, "tab")).toBe(3);
    expect(byRole(html, "tab", "Files")?.attrs["aria-selected"]).toBe("true");
    expect(byRole(html, "tab", "Media")?.attrs["aria-selected"]).toBe("false");
    expect(byRole(html, "tab", "Links")?.attrs["aria-selected"]).toBe("false");
  });

  it("heads itself once: Back, then the title, never a close", () => {
    const content = scripted("media", { status: "ready", rows: [] });
    for (const [scope, locale, back] of [
      ["dm", "en", "Back to profile"],
      ["channel", "en", "Back to members"],
      ["dm", "tr", "Profile d\u{f6}n"],
      ["channel", "tr", "\u{dc}yelere d\u{f6}n"],
    ] as const) {
      const html = render(content, scope, locale);
      expect(byRole(html, "button", back)).not.toBeNull();
      expect(countRole(html, "button")).toBe(1);
      expect(html.match(/Shared with Kenji/g)).toHaveLength(1);
      expect(html).not.toContain("Close shared content");
      expect(html).not.toContain("Payla\u{15f}\u{131}lan i\u{e7}eri\u{11f}i kapat");
    }
  });

  it("shows no Back as a Canvas window of its own, where there is no column view to return to", () => {
    const html = render(scripted("media", { status: "ready", rows: [] }), "channel", "en", undefined, null);
    expect(byRole(html, "button", "Back to members")).toBeNull();
    expect(html).toContain("Shared with Kenji");
    expect(countRole(html, "tab")).toBe(3);
  });

  it("names the search by the tab: names for media and files, links for links", () => {
    const links = render(scripted("links", { status: "ready", rows: [] }));
    expect(links).toContain("Search links");
  });

  it("draws the rows of a tab as a list, and Media as a grid of tiles", () => {
    const files = render(scripted("files", { status: "ready", rows: [row("a"), row("b")] }));
    expect(byRole(files, "list", "Shared files")).not.toBeNull();
    expect(files).toContain('data-layout="row"');
    const media = render(scripted("media", { status: "ready", rows: [row("a")] }));
    expect(media).toContain('data-part="grid"');
    expect(media).toContain('data-layout="tile"');
  });

  it("says a tab is empty, in words of its kind and of the place", () => {
    expect(render(scripted("media", { status: "ready" }))).toContain("No photos or videos yet");
    expect(render(scripted("files", { status: "ready" }), "channel")).toContain(
      "Files shared in this channel appear here.",
    );
    const links = render(scripted("links", { status: "ready" }));
    expect(links).toContain("No links yet");
    expect(links).toContain("Links shared in this conversation appear here.");
    // Nothing more to read: no way on is offered.
    expect(links).not.toContain("Keep looking");
  });

  it("says a search matches nothing of what has loaded, with the search quoted", () => {
    const html = render(scripted("files", { status: "ready", rows: [row("a", "plan.pdf")] }, "zzz"));
    expect(html).toContain("Nothing matches \u{201c}zzz\u{201d} in what has loaded.");
    expect(html).not.toContain('data-testid="row"');
  });

  it("offers to keep looking once a list stopped asking by itself, with or without a match yet", () => {
    const stalled = { status: "ready" as const, cursor: "c9", dry: STALL_PAGES };
    const none = render(scripted("files", stalled));
    expect(none).toContain("No files yet");
    expect(byRole(none, "button", "Keep looking")).not.toBeNull();
    const hidden = render(scripted("files", { ...stalled, rows: [row("a", "plan.pdf")] }, "zzz"));
    expect(hidden).toContain("Nothing matches");
    expect(byRole(hidden, "button", "Keep looking")).not.toBeNull();
    const withRows = render(scripted("files", { ...stalled, rows: [row("a")] }));
    expect(byRole(withRows, "button", "Keep looking")).not.toBeNull();
  });

  it("marks the way on with an observer's mark while more can be read, and says the end once it cannot", () => {
    const more = render(scripted("files", { status: "ready", rows: [row("a")], cursor: "c1" }));
    expect(hasPart(more, "shared-list", "sentinel")).toBe(true);
    expect(more).not.toContain("everything in this conversation");
    const done = render(scripted("files", { status: "ready", rows: [row("a")] }));
    expect(hasPart(done, "shared-list", "sentinel")).toBe(false);
    expect(done).toContain("That&#x27;s everything in this conversation.");
    expect(render(scripted("files", { status: "ready", rows: [row("a")] }), "channel")).toContain(
      "That&#x27;s everything in this channel.",
    );
  });

  it("says older messages are being looked through while the next page reads", () => {
    const html = render(scripted("files", { status: "more", rows: [row("a")], cursor: "c1" }));
    expect(html).toContain("Looking through older messages\u{2026}");
    expect(hasPart(html, "shared-list", "sentinel")).toBe(false);
    expect(html).toContain('aria-busy="true"');
  });

  it("shows a failed first page with its reason and Try again", () => {
    const html = render(
      scripted("files", { status: "error", errorCode: "dm_attachment_internal", failedFirst: true }),
    );
    expect(html).toContain("Shared content didn&#x27;t load");
    expect(html).toContain("Something went wrong on this device.");
    expect(byRole(html, "button", "Try again")).not.toBeNull();
  });

  it("keeps the rows and offers Try again under them when a later page failed", () => {
    const html = render(
      scripted("files", { status: "error", errorCode: "dm_attachment_internal", rows: [row("a")], cursor: "c1" }),
    );
    expect(html).toContain('data-testid="row"');
    expect(html).toContain("The next part didn&#x27;t load.");
    expect(byRole(html, "button", "Try again")).not.toBeNull();
    expect(hasPart(html, "shared-list", "sentinel")).toBe(false);
  });

  it("shows no empty state while the first page is on its way", () => {
    const html = render(scripted("media", { status: "loading" }));
    expect(html).not.toContain("No photos or videos yet");
    expect(html).toContain('aria-busy="true"');
  });

  it("leaves out the rows it is told to hide, and draws the others (T29j: a blocked author's files)", () => {
    const blocked = (entry: Row) => entry.key.startsWith("b-");
    const html = render(
      scripted("files", { status: "ready", rows: [row("a-1"), row("b-1"), row("a-2"), row("b-2")] }),
      "channel",
      "en",
      blocked,
    );
    expect(html).toContain(">a-1<");
    expect(html).toContain(">a-2<");
    expect(html).not.toContain("b-1");
    expect(html).not.toContain("b-2");
    // The same rows with nobody blocked all show.
    const all = render(scripted("files", { status: "ready", rows: [row("a-1"), row("b-1")] }), "channel");
    expect(all).toContain(">b-1<");
  });

  it("says a tab is empty when every file in it is hidden, not that a search found nothing", () => {
    const html = render(
      scripted("files", { status: "ready", rows: [row("b-1"), row("b-2")] }),
      "channel",
      "en",
      () => true,
    );
    expect(html).toContain("No files yet");
    expect(html).toContain("Files shared in this channel appear here.");
    expect(html).not.toContain("Nothing matches");
    expect(html).not.toContain('data-testid="row"');
  });

  it("still says nothing matches a search when the rows it hides are only the search's", () => {
    const html = render(
      scripted("files", { status: "ready", rows: [row("a-1", "plan.pdf"), row("b-1", "zzz.pdf")] }, "zzz"),
      "channel",
      "en",
      (entry) => entry.key.startsWith("b-"),
    );
    expect(html).toContain("Nothing matches \u{201c}zzz\u{201d} in what has loaded.");
    expect(html).not.toContain("b-1");
  });

  it("offers Keep looking when a hidden author's pages exhaust the list's patience", () => {
    const stalled = { status: "ready" as const, cursor: "c9", dry: STALL_PAGES, rows: [row("b-1")] };
    const html = render(scripted("files", stalled), "channel", "en", () => true);
    expect(html).toContain("No files yet");
    expect(byRole(html, "button", "Keep looking")).not.toBeNull();
  });

  it("speaks Turkish", () => {
    const html = render(scripted("files", { status: "ready" }), "dm", "tr");
    expect(html).toContain("Hen\u{fc}z dosya yok");
    expect(byRole(html, "tab", "Dosyalar")).not.toBeNull();
    expect(byRole(html, "button", "Profile d\u{f6}n")).not.toBeNull();
  });
});
