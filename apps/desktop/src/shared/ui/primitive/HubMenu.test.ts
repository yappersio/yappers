import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { HubMenu, type HubMenuEntry } from "./HubMenu";

const entries: HubMenuEntry[] = [
  {
    kind: "group",
    id: "edit",
    label: "Edit",
    items: [
      { id: "copy", label: "Copy link", shortcut: ["Ctrl", "C"], onSelect: () => undefined },
      { id: "rename", label: "Rename", description: "Only on this device", onSelect: () => undefined },
    ],
  },
  { kind: "checkbox", id: "pin", label: "Pinned", checked: true, onCheckedChange: () => undefined },
  {
    kind: "radio-group",
    id: "density",
    label: "Density",
    value: "compact",
    items: [
      { value: "comfortable", label: "Comfortable" },
      { value: "compact", label: "Compact" },
    ],
    onValueChange: () => undefined,
  },
  { kind: "submenu", id: "move", label: "Move to", items: [] },
  { kind: "separator", id: "danger-zone" },
  { id: "delete", label: "Delete", tone: "danger", disabled: true, onSelect: () => undefined },
];

function render(open: boolean) {
  return renderToStaticMarkup(
    createElement(HubMenu, { label: "Channel actions", items: entries, portal: false, defaultOpen: open }),
  );
}

describe("HubMenu markup", () => {
  it("renders the menu button closed", () => {
    const html = render(false);
    expect(html).toContain('aria-haspopup="menu"');
    expect(html).toContain('aria-expanded="false"');
    expect(html).not.toContain('role="menu"');
  });

  it("renders every entry kind with its role, state and anatomy part", () => {
    const html = render(true);
    expect(html).toContain('aria-expanded="true"');
    expect(html).toContain('role="menu"');
    expect(html).toContain('aria-label="Channel actions"');
    expect(html).toMatch(/role="group"[^>]*data-part="group"/);
    expect(html).toContain('data-part="group-label"');
    expect(html).toMatch(/role="menuitemcheckbox" aria-checked="true"/);
    expect(html).toContain('data-part="checkbox-item"');
    expect(html).toMatch(/role="menuitemradio" aria-checked="false"/);
    expect(html).toMatch(/role="menuitemradio" aria-checked="true"/);
    expect(html).toContain('data-part="radio-group"');
    expect(html).toMatch(/aria-haspopup="menu" aria-expanded="false"[^>]*data-part="submenu-trigger"/);
    expect(html).toContain('role="separator"');
    expect(html).toContain('aria-keyshortcuts="Control+C"');
    expect(html).toContain('data-part="viewport"');
    expect(html).toContain('data-part="item-shortcut"');
    expect(html).toContain('data-part="item-description"');
  });

  it("keeps disabled rows focusable and marks the danger tone", () => {
    const html = render(true);
    expect(html).toMatch(/aria-disabled="true"[^>]*data-disabled=""[^>]*data-part="item" data-tone="danger"/);
    expect(html).not.toMatch(/role="menuitem"[^>]* disabled=""/);
  });
});
