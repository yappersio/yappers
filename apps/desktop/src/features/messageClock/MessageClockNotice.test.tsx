import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import type { Locale } from "../../i18n/locale";
import type { AppSettingsPlatform } from "../../shared/platform/appSettings";

import { ClockHelpContent } from "./MessageClockNotice";

function render(platform: AppSettingsPlatform, language: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={language} systemLanguages={[language]}>
      <ClockHelpContent platform={platform} detail="note" />
    </I18nProvider>,
  );
}

describe("the clock help (#37)", () => {
  it("offers the settings button where the OS page opens", () => {
    for (const platform of ["windows", "macos", "android"] as const) {
      expect(render(platform), platform).toContain("Open date &amp; time settings");
    }
  });

  it("shows the steps alone on Linux and iOS", () => {
    const linux = render("linux");
    expect(linux).not.toContain("Open date &amp; time settings");
    expect(linux).toContain("timedatectl set-ntp true");
    const ios = render("ios");
    expect(ios).not.toContain("Open date &amp; time settings");
    expect(ios).toContain("Settings &gt; General &gt; Date &amp; Time");
  });

  it("names the button in every language", () => {
    expect(render("windows", "tr")).toContain("Tarih ve saat ayarlarını aç");
    expect(render("windows", "de")).toContain("Datum- und Uhrzeiteinstellungen öffnen");
    expect(render("windows", "es")).toContain("Abrir ajustes de fecha y hora");
    expect(render("windows", "fr")).toContain("Ouvrir les réglages de date et d&#x27;heure");
    expect(render("windows", "pt-BR")).toContain("Abrir configurações de data e hora");
  });
});
