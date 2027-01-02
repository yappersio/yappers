import { openUrl } from "@tauri-apps/plugin-opener";
import { act } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { confirmQueue } from "../../shared/ui/overlay/useConfirm";
import { installMiniDom } from "../../test/miniDom";
import { ReleaseNotes } from "./ReleaseNotes";
import { parseReleaseNotes } from "./notesBlocks";
import { MAX_NOTES_CHARS } from "./updateModel";

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

const NOTES = "Yappers 0.0.9 beta.\n\n**Screen sharing and calls**\n- Controlling a shared screen works properly: taps land where you touch.\n- Full screen fills the whole screen in the Canvas layout too.\n\n**Sounds**\n- If the sound engine stops working, Yappers restarts it.\n\nYour chats, friends and settings stay as they are.\n\n| Platform | File |\n|---|---|\n| Windows 10/11 (x64) | `Yappers_0.0.9_x64-setup.exe` |";

/** The notes as drawn, without the attributes that only style or set the direction. */
function drawn(notes: string): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}><ReleaseNotes notes={notes} /></I18nProvider>,
  )
    .replace(/^<div[^>]*>|<\/div>$/gu, "")
    .replace(/ (?:class|dir|rel|data-[a-z-]+)="[^"]*"/gu, "")
    .replace(/<\/?span>/gu, "");
}

afterEach(() => vi.unstubAllGlobals());

describe("release notes", () => {
  it("asks before a link opens, as every link of the app does", async () => {
    const document = installMiniDom();
    const { createRoot } = await import("react-dom/client");
    const container = document.createElement("div");
    const root = createRoot(container as unknown as Element);
    await act(async () => root.render(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}><ReleaseNotes notes="[notes](https://example.com/n)" /></I18nProvider>));
    await act(async () => container.querySelector("a")!.click());
    expect(confirmQueue.head()?.request.title).toBe("Open this link?");
    expect(openUrl).not.toHaveBeenCalled();
    confirmQueue.drain();
    await act(async () => root.unmount());
  });

  it("draws a real release: headings, lists and paragraphs, without the file table", () => {
    expect(drawn(NOTES)).toBe(
      "<p>Yappers 0.0.9 beta.</p>"
      + "<h4>Screen sharing and calls</h4>"
      + "<ul><li>Controlling a shared screen works properly: taps land where you touch.</li>"
      + "<li>Full screen fills the whole screen in the Canvas layout too.</li></ul>"
      + "<h4>Sounds</h4><ul><li>If the sound engine stops working, Yappers restarts it.</li></ul>"
      + "<p>Your chats, friends and settings stay as they are.</p>",
    );
  });

  it("draws marked headings, numbers and one nested level", () => {
    expect(drawn("# One\r\n## Two ##\r\n3. a\r\n   - b\r\n     - c\r\n4. d\r\n   goes on\r\n\r\n* e"))
      .toBe("<h4>One</h4><h4>Two</h4><ol start=\"3\"><li>a<ul><li>b</li><li>c</li></ul></li><li>d\ngoes on</li></ol><ul><li>e</li></ul>");
  });

  it("draws bold, italic and code", () => {
    expect(drawn("**a** __b__ *c* `d **e**`")).toBe("<p><strong>a</strong> <strong>b</strong> <em>c</em> <code>d **e**</code></p>");
  });

  it("links only http and https addresses, by their label", () => {
    expect(drawn("[the **site**](https://example.com/a_(b)) and https://example.com/c"))
      .toBe("<p><a href=\"https://example.com/a_(b)\">the site</a> and <a href=\"https://example.com/c\">https://example.com/c</a></p>");
    expect(drawn("[a](javascript:alert) [b](file:///c) [c](//d) ![e](https://f.example/g.png) `[h](https://i.example)`"))
      .toBe("<p>a b c e <code>[h](https://i.example)</code></p>");
  });

  it("keeps what it does not know as text, and makes no HTML of it", () => {
    expect(drawn("<img src=x onerror=y>\n\n#tag ||shown|| a | b\n\n**open")).toBe(
      "<p>&lt;img src=x onerror=y&gt;</p><p>#tag ||shown|| a | b</p><p>**open</p>",
    );
  });

  it("keeps a fenced block whole, whatever its lines look like", () => {
    expect(parseReleaseNotes("```\n# a\n\n- b\n```")).toEqual([
      { kind: "text", document: [{ kind: "code", language: null, text: "# a\n\n- b" }] },
    ]);
  });

  it("reads no more than the bound", () => {
    expect(parseReleaseNotes("a".repeat(MAX_NOTES_CHARS + 5))).toEqual([
      { kind: "text", document: [{ kind: "paragraph", children: [{ kind: "text", text: "a".repeat(MAX_NOTES_CHARS) }] }] },
    ]);
  });
});
