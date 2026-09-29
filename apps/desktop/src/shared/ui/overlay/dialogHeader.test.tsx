import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { byRole, hasPart } from "../../../test/markup";
import { HubDialog } from "./HubDialog";

function render(props: { headerActions?: boolean; draggable?: boolean } = {}): string {
  return renderToStaticMarkup(
    <HubDialog
      open
      portal={false}
      onClose={() => {}}
      title="report.pdf"
      description="Document"
      closeLabel="Close"
      headerActions={props.headerActions === true ? <button type="button">Save</button> : undefined}
      draggable={props.draggable}
    >
      <p>Body</p>
    </HubDialog>,
  );
}

describe("HubDialog header actions and drag grip (the attachment viewer's window)", () => {
  it("has neither an actions slot nor a grip unless asked", () => {
    const html = render();
    expect(hasPart(html, "dialog", "header-actions")).toBe(false);
    expect(html).not.toContain("data-draggable");
  });

  it("puts the actions between the title and the close button", () => {
    const html = render({ headerActions: true });
    expect(hasPart(html, "dialog", "header-actions")).toBe(true);
    expect(byRole(html, "button", "Save")).not.toBeNull();
    const at = (needle: string) => html.indexOf(needle);
    expect(at('data-part="title"')).toBeLessThan(at('data-part="header-actions"'));
    expect(at('data-part="header-actions"')).toBeLessThan(at('data-part="close"'));
  });

  it("marks the header and the content as a grip when draggable", () => {
    const html = render({ draggable: true });
    expect(html.match(/data-draggable=""/g)).toHaveLength(2);
    expect(html).toMatch(/<header[^>]*data-part="header"[^>]*data-draggable=""/);
    expect(html).toMatch(/<section[^>]*data-part="content"[^>]*data-draggable=""/);
  });
});
