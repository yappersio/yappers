// Rendered with `renderToStaticMarkup` and `portal={false}` (the codebase's
// pattern for a static specimen of a `HubDialog`-based component, e.g.
// shared/ui/overlay/overlays.test.tsx). Submitting and the async enable-admin
// round trip need a real browser; kept in the scratchpad for the reviewers.

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { AdminEnableModal } from "./AdminEnableModal";

function render() {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <AdminEnableModal
        sessionId={1}
        accountId="account-1"
        onSnapshot={() => undefined}
        onClose={() => undefined}
        portal={false}
      />
    </I18nProvider>,
  );
}

describe("AdminEnableModal", () => {
  it("hides every recovery-word field as type=password until revealed", () => {
    const html = render();
    const passwordFields = html.match(/type="password"/g) ?? [];
    const textFields = html.match(/data-scope="secret-field"[^>]*type="text"/g) ?? [];
    expect(passwordFields.length).toBe(12);
    expect(textFields.length).toBe(0);
  });

  it("renders a grid of 12 recovery-word cells with a shared reveal toggle", () => {
    const html = render();
    expect(html).toContain('data-scope="admin-seed"');
    expect(html).toContain('data-count="12"');
    expect(byRole(html, "button", "Show words")).not.toBeNull();
  });

  it("keeps Enable administration disabled until at least one word is typed", () => {
    const html = render();
    const submit = byRole(html, "button", "Enable administration");
    expect(submit).not.toBeNull();
    expect(submit?.attrs["aria-disabled"]).toBe("true");
  });
});
