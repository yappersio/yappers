import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { hasPart, parseMarkup, textContent } from "../../../test/markup";
import { SheetPanel } from "./HubSheet";

describe("SheetPanel", () => {
  it("is the sheet's padded content part, carrying the caller's class and hooks", () => {
    const html = renderToStaticMarkup(
      <SheetPanel className="device-inspector" data-device-target="a:1">
        <p>Body</p>
      </SheetPanel>,
    );
    expect(hasPart(html, "sheet", "panel")).toBe(true);
    const root = parseMarkup(html).children[0];
    expect(root.attrs.class.split(/\s+/)).toEqual([
      "device-inspector", "hub-has-scope", "hub-scope-sheet", "hub-has-part", "hub-part-panel",
    ]);
    expect(root.attrs["data-scope"]).toBe("sheet");
    expect(root.attrs["data-part"]).toBe("panel");
    expect(root.attrs["data-device-target"]).toBe("a:1");
    expect(textContent(root)).toBe("Body");
  });
});
