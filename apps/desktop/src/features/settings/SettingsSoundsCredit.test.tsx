import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent } from "../../test/markup";

import { SettingsSoundsCredit } from "./SettingsAboutSection";

function credit(locale: "en" | "tr"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <SettingsSoundsCredit />
    </I18nProvider>,
  );
}

describe("the interface sounds notice in About", () => {
  it("names Cuelume, its author and the licence", () => {
    const words = textContent(parseMarkup(credit("en")));
    expect(words).toContain("Cuelume");
    expect(words).toContain("Daniel Belyi");
    expect(words).toContain("MIT");
  });

  it("is headed, with the licence's own text behind a disclosure", () => {
    const html = credit("en");
    expect(byRole(html, "region", "Interface sounds")).not.toBeNull();
    const button = byRole(html, "button", "Interface sounds licence (MIT)");
    expect(button?.attrs["aria-expanded"]).toBe("false");
  });

  it("carries the copyright holder and the licence's condition", () => {
    const html = credit("en");
    expect(html).toContain("MIT License");
    expect(html).toContain("Copyright (c) 2026 Daniel Belyi");
    expect(html).toContain("The above copyright notice and this permission notice shall be included in all");
  });

  it("speaks Turkish, with the same name and licence", () => {
    const html = credit("tr");
    const words = textContent(parseMarkup(html));
    expect(words).toContain("Cuelume");
    expect(words).toContain("Daniel Belyi");
    expect(byRole(html, "region", "Aray\u00fcz sesleri")).not.toBeNull();
    expect(html).toContain("Aray\u00fcz sesleri lisans\u0131 (MIT)");
    expect(html).toContain("Copyright (c) 2026 Daniel Belyi");
  });
});
