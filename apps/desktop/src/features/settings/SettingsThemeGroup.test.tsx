import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { themeStateStore } from "../../shared/theme/themeState";
import type { ThemeFile } from "../../shared/theme/themeData";
import { SettingsThemeGroup } from "./SettingsThemeGroup";

const SAND: ThemeFile = {
  format: 1,
  name: "Sand & Sea",
  author: "Mira",
  base: "sky",
  scheme: "light",
  colours: { "--hub-accent": "#0f6b62" },
};

function render(locale: "en" | "tr"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <SettingsThemeGroup />
    </I18nProvider>,
  );
}

afterEach(() => {
  themeStateStore.setState({ installed: null, preview: null, saveFailed: false });
});

describe("SettingsThemeGroup", () => {
  for (const locale of ["en", "tr"] as const) {
    it(`names the installed theme, its author, its layout and the presets in ${locale}`, () => {
      themeStateStore.setState({ installed: SAND, preview: null, saveFailed: false });
      const html = render(locale);
      expect(html).toContain("Sand &amp; Sea");
      expect(html).toContain("Mira");
      expect(html).toContain("Open Sky");
      expect(html).toContain(locale === "en" ? "Export theme" : "Temayı dışa aktar");
      expect(html).toContain(locale === "en" ? "Remove theme" : "Temayı kaldır");
      expect(html).toContain(locale === "en" ? "Threshold presets" : "Threshold hazır temaları");
      expect(html).toContain(locale === "en" ? "Amber" : "Kehribar");
    });
  }

  it("says so when no theme is installed, and names a pending preview", () => {
    let html = render("en");
    expect(html).toContain("None. The layout");
    themeStateStore.setState({ installed: null, preview: { ...SAND, name: "Preview" }, saveFailed: false });
    html = render("en");
    expect(html).toContain("Previewing Preview");
  });
});
