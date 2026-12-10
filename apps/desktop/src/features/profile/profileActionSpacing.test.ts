import { describe, expect, it, vi } from "vitest";

const { readFileSync } = await vi.importActual<{ readFileSync(path: URL, encoding: "utf8"): string }>("node:fs");
const css = readFileSync(new URL("../../styles/features/profile-actions.css", import.meta.url), "utf8");

describe("profile action list spacing", () => {
  it("separates every row of every group by the one token gap, whatever wrapper a row has", () => {
    const rows = /\.hub-scope-profile-action\.hub-part-rows \{[^}]*\}/u.exec(css)?.[0] ?? "";
    expect(rows).toContain("display: grid");
    expect(rows).toContain("gap: var(--hub-space-1)");
    const wrappers = /\.hub-scope-profile-action\.hub-part-rows > \* \{[^}]*\}/u.exec(css)?.[0] ?? "";
    expect(wrappers).toContain("margin: 0");
    expect(wrappers).toContain("padding: 0");
  });

  it("gives every row the same press height and icon column", () => {
    const press = /\.hub-scope-profile-action\.hub-part-press \{[^}]*\}/u.exec(css)?.[0] ?? "";
    expect(press).toContain("min-block-size: var(--hub-control-lg");
    expect(press).toContain("grid-template-columns: var(--hub-icon-lg");
  });
});
