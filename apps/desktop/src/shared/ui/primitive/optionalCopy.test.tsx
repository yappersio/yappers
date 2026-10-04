import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { byRole, parseMarkup, textContent, type MarkupNode } from "../../../test/markup";
import { HubCallout } from "./HubCallout";
import { HubEmptyState } from "./HubEmptyState";

function parts(node: MarkupNode, scope: string, part: string): MarkupNode[] {
  const found = node.attrs["data-scope"] === scope && node.attrs["data-part"] === part ? [node] : [];
  return found.concat(node.children.flatMap((child) => parts(child, scope, part)));
}

describe("optional copy in existing feedback primitives", () => {
  it("omits an absent empty-state caption without losing its title or recovery action", () => {
    const html = renderToStaticMarkup(<HubEmptyState title="Pick someone" actions={<a href="/people">People</a>} />);
    const root = parseMarkup(html);
    expect(parts(root, "empty-state", "description")).toHaveLength(0);
    expect(textContent(parts(root, "empty-state", "title")[0])).toBe("Pick someone");
    expect(byRole(html, "link", "People")?.attrs.href).toBe("/people");
    expect(html).not.toContain("aria-describedby");
  });

  it("keeps the exact supplied privacy/error description and action", () => {
    const detail = "History is unavailable. Retry without deleting this device.";
    const html = renderToStaticMarkup(<HubEmptyState title="History unavailable" description={detail} actions={<button type="button">Retry</button>} />);
    expect(textContent(parts(parseMarkup(html), "empty-state", "description")[0])).toBe(detail);
    expect(byRole(html, "button", "Retry")).not.toBeNull();
  });

  it.each([undefined, null])("omits an absent callout body while retaining state, tone and action (%s)", (children) => {
    const html = renderToStaticMarkup(<HubCallout tone="danger" title="Network stopped" actions={<a href="/activity">View activity</a>}>{children}</HubCallout>);
    const root = parseMarkup(html);
    expect(parts(root, "callout", "body")).toHaveLength(0);
    expect(parts(root, "callout", "root")[0].attrs["data-tone"]).toBe("danger");
    expect(textContent(parts(root, "callout", "title")[0])).toBe("Network stopped");
    expect(byRole(html, "link", "View activity")?.attrs.href).toBe("/activity");
    expect(html).not.toContain("aria-describedby");
  });

  it("retains a supplied callout error body and its controls", () => {
    const html = renderToStaticMarkup(<HubCallout tone="warning" title="Refresh failed" actions={<button type="button">Retry</button>}>Some information may be out of date.</HubCallout>);
    expect(textContent(parts(parseMarkup(html), "callout", "body")[0])).toBe("Some information may be out of date.");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
  });
});
