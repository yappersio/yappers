import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { StickerTab } from "./StickerTab";

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const css = readFileSync(new URL("./expressions.css", import.meta.url), "utf8").replace(/\r\n/g, "\n");

function render(): string {
  return renderToStaticMarkup(
    <MemoryRouter initialEntries={[{ pathname: "/messages", state: { accountId: "a".repeat(64) } }]}>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <StickerTab />
      </I18nProvider>
    </MemoryRouter>,
  );
}

/** The declarations of the first rule whose selector is exactly `selector`. */
function rule(selector: string): string {
  const start = css.indexOf(`\n${selector} {`);
  expect(start, selector).toBeGreaterThanOrEqual(0);
  return css.slice(css.indexOf("{", start) + 1, css.indexOf("}", start));
}

describe("the sticker picker's layout (owner 2026-12-04)", () => {
  it("keeps its actions in two icon buttons beside the search, not a wall of text rows", () => {
    const html = render();
    expect(html).toMatch(/aria-label="Add stickers"[^>]*aria-haspopup="menu"|aria-haspopup="menu"[^>]*aria-label="Add stickers"/);
    expect(html).toContain('aria-label="Manage stickers"');
    // The four add flows live in the closed menu, so none of them is on the page.
    for (const flow of ["Create", "Import pack from file", "Import pack from link"]) {
      expect(html).not.toContain(`>${flow}<`);
    }
    expect(html).not.toContain("hub-expression-sticker-actions");
    const toolbar = html.slice(html.indexOf("hub-expression-sticker-toolbar"), html.indexOf("hub-expression-sticker-packs"));
    expect(toolbar).toContain('aria-label="Search stickers"');
    expect(toolbar).toContain('aria-label="Manage stickers"');
  });

  it("puts the packs in a tab row, the first one selected, over three-column sections", () => {
    const html = render();
    expect(html).toContain('role="tablist" aria-label="Sticker packs"');
    const tabs = [...html.matchAll(/role="tab"[^>]*aria-selected="(true|false)"/g)].map((match) => match[1]);
    expect(tabs.length).toBeGreaterThan(1);
    expect(tabs[0]).toBe("true");
    expect(tabs.slice(1).every((selected) => selected === "false")).toBe(true);
    expect(html).toContain('role="tabpanel"');
    expect(html).toContain('aria-colcount="3"');
    expect(html).not.toContain('aria-colcount="4"');
    expect(html).toContain('aria-label="Add your pack"');
  });

  it("lets the list take the room left and scroll itself, never a fixed height a short window clips", () => {
    const list = rule(".hub-expression-sticker-list");
    expect(list).toMatch(/overflow-y:\s*auto/);
    expect(list).toMatch(/min-block-size:\s*0/);
    expect(list).not.toMatch(/max-block-size/);
    expect(rule(".hub-scope-expression-picker.hub-part-body:has(> .hub-part-sticker)")).toMatch(/flex-direction:\s*column/);
    const part = rule(".hub-scope-expression-picker.hub-part-sticker");
    expect(part).toMatch(/min-block-size:\s*0/);
    expect(part).toMatch(/flex:\s*1 1 auto/);
    expect(rule(".hub-expression-sticker-tabs")).toMatch(/overflow-x:\s*auto/);
  });
});
