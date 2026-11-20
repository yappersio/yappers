import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, describedBy, isChecked } from "../../test/markup";
import { SettingsAppIconRow } from "./SettingsAppIconRow";

function render(locale: "en" | "tr", checked = false, mobile = true): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <SettingsAppIconRow mobile={mobile} checked={checked} onCheckedChange={() => undefined} />
    </I18nProvider>,
  );
}

describe("SettingsAppIconRow", () => {
  it.each([
    ["en", "Match app icon to look", "The home screen icon follows the active look."],
    ["tr", "Uygulama simgesi görünüme uysun", "Ana ekran simgesi etkin görünümü izler."],
  ] as const)("shows the %s switch, off by default, with its own description", (locale, label, description) => {
    const html = render(locale);
    expect(byRole(html, "switch", label)).not.toBeNull();
    expect(isChecked(html, label)).toBe(false);
    expect(describedBy(html, "switch", label)).toBe(description);
  });

  it("shows the stored on state", () => {
    const html = render("en", true);
    expect(isChecked(html, "Match app icon to look")).toBe(true);
  });

  it("does not exist on desktop, where the icon is automatic", () => {
    expect(render("en", false, false)).toBe("");
  });
});
