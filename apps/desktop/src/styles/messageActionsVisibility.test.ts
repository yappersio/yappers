// The message row's action bar shows on hover, on keyboard focus and while a layer it opened is
// open; a mouse click focuses the row but must not pin the bar. Read from the CSS, because the
// failure is state no unit of the model sees.

import { beforeAll, describe, expect, it, vi } from "vitest";

let composites = "";
let skins = "";
beforeAll(async () => {
  const { readFileSync } = await vi.importActual<{
    readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
  const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8").replace(/\r?\n/g, "\n");
  composites = read("./components/composites.css");
  skins = read("./skins/composites.css");
});

describe("the message row's action bar", () => {
  it("is shown by hover, keyboard focus and an open layer", () => {
    const end = composites.indexOf("[data-actions-open]) > .hub-part-toolbar");
    expect(end).toBeGreaterThan(-1);
    const selector = composites.slice(composites.lastIndexOf(".hub-scope-message-row", end), end);
    expect(selector).toContain(":hover");
    expect(selector).toContain(":focus-visible");
    expect(selector).toContain(":has(:focus-visible)");
  });

  it("is hidden until then, and takes no pointer while hidden", () => {
    const base = composites.slice(composites.indexOf(".hub-scope-message-row.hub-part-toolbar {"));
    const body = base.slice(0, base.indexOf("}"));
    expect(body).toMatch(/opacity: 0/);
    expect(body).toMatch(/pointer-events: none/);
  });

  it("is never pinned by a click: no message-row rule reveals it on :focus-within", () => {
    for (const css of [composites, skins]) {
      for (const line of css.split("\n")) {
        if (line.includes("hub-scope-message-row") && line.includes(":focus-within")) {
          throw new Error(`a row rule still pins on :focus-within: ${line.trim()}`);
        }
      }
    }
  });
});
