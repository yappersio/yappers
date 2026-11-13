import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";
import { PairDeviceStatus } from "./PairingFlow";

function render(approved: boolean, busy: boolean): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <PairDeviceStatus approved={approved} busy={busy} mobile={false} portal={false} onClose={() => undefined} />
    </I18nProvider>,
  );
}

describe("pairing status", () => {
  it("shows the shared animation, one step line and the busy action while approving", () => {
    const html = render(false, true);
    expect(byRole(html, "heading", "Pair new device")).not.toBeNull();
    expect(hasPart(html, "status", "stage")).toBe(true);
    expect(html).toMatch(/data-scope="status" data-part="stage" data-state="running"/);
    expect(html).toContain("Connecting…");
    expect(html).not.toContain("Pairing code");
    expect(byRole(html, "button", "Details")).not.toBeNull();
    expect(byRole(html, "button", "Pair")).not.toBeNull();
    expect(html).toContain('aria-busy="true"');
    // The close is offered but locked while the approval runs.
    expect(html).toMatch(/aria-label="Close"[^>]*aria-disabled="true"/);
    expect(html.indexOf('data-part="stage"')).toBeLessThan(html.indexOf('data-part="footer"'));
  });

  it("replaces the animation with the result in the same fixed stage", () => {
    const html = render(true, false);
    expect(byRole(html, "heading", "Device approved")).not.toBeNull();
    expect(html).toMatch(/data-scope="status" data-part="stage" data-state="result"/);
    expect(html).toContain("The device was added. It may take a moment to catch up.");
    expect(html).not.toContain("Connecting…");
    expect(hasPart(html, "status", "art")).toBe(true);
    expect(byRole(html, "button", "Close")).not.toBeNull();
  });
});
