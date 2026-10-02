import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { SettingsEmojiCredit } from "./SettingsAboutSection";

describe("bundled emoji attribution", () => {
  it("credits artwork, maintainers, licences and the primary sources in both languages", () => {
    for (const locale of ["en", "tr"] as const) {
      const html = renderToStaticMarkup(<I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <SettingsEmojiCredit />
      </I18nProvider>);
      for (const credit of ["Twitter", "jdecked/twemoji", "CC BY 4.0", "creativecommons.org/licenses/by/4.0/",
        "Emojibase", "MIT", "Unicode CLDR", "Unicode License v3", "Miles Johnson",
        "UNICODE LICENSE V3", "COPYRIGHT AND PERMISSION NOTICE"]) expect(html, credit).toContain(credit);
      expect(byRole(html, "button", locale === "en" ? "Emoji sources and licences" : "Emoji kaynaklar\u0131 ve lisanslar\u0131"))
        .not.toBeNull();
    }
  });
});
