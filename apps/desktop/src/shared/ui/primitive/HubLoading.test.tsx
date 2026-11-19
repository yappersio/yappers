import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { byRole, hasPart, parseMarkup, textContent } from "../../../test/markup";
import { HubLoading } from "./HubLoading";

describe("HubLoading", () => {
  it("is one busy status named only for assistive technology, with the look's mark", () => {
    const html = renderToStaticMarkup(<HubLoading size="screen" label="Loading" />);
    expect(byRole(html, "status", "Loading")?.attrs["aria-busy"]).toBe("true");
    expect(hasPart(html, "loading", "art")).toBe(true);
    expect(html).toContain("hub-scope-brand-bird");
    // The word is the hidden name, never a visible line.
    expect(html).not.toContain("hub-part-step");
  });

  it("renders a surface's own skeleton for panel and inline sizes, without an extra box", () => {
    const html = renderToStaticMarkup(
      <HubLoading size="panel" label="Loading">
        <span data-testid="skeleton" />
      </HubLoading>,
    );
    expect(byRole(html, "status", "Loading")).not.toBeNull();
    expect(html).toContain('data-testid="skeleton"');
    expect(html).not.toContain("hub-part-art");
    expect(textContent(parseMarkup(html))).toBe("Loading");
  });
});
