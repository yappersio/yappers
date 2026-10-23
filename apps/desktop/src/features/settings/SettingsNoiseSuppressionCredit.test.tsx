import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, parseMarkup, textContent } from "../../test/markup";

import { SettingsNoiseSuppressionCredit } from "./SettingsAboutSection";

function credit(locale: "en" | "tr"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <SettingsNoiseSuppressionCredit />
    </I18nProvider>,
  );
}

describe("the noise suppression notice in About", () => {
  it("names RNNoise and its authors, the library that carries it and the licence", () => {
    const words = textContent(parseMarkup(credit("en")));
    expect(words).toContain("RNNoise");
    expect(words).toContain("Jean-Marc Valin");
    expect(words).toContain("Xiph.Org Foundation");
    expect(words).toContain("nnnoiseless");
    expect(words).toContain("Joe Neeman");
    expect(words).toContain("BSD-3-Clause");
  });

  it("is headed, with the licence's own text behind a disclosure", () => {
    const html = credit("en");
    expect(byRole(html, "region", "Noise suppression")).not.toBeNull();
    const button = byRole(html, "button", "RNNoise licence");
    expect(button?.attrs["aria-expanded"]).toBe("false");
  });

  it("carries every copyright holder the licence lists and its three conditions", () => {
    const html = credit("en");
    for (const holder of [
      "Copyright (c) 2020, Joe Neeman",
      "Copyright (c) 2017, Mozilla",
      "Copyright (c) 2007-2017, Jean-Marc Valin",
      "Copyright (c) 2005-2017, Xiph.Org Foundation",
      "Copyright (c) 2003-2004, Mark Borgerding",
    ]) {
      expect(html, holder).toContain(holder);
    }
    expect(html).toContain("Redistributions of source code must retain");
    expect(html).toContain("Redistributions in binary form must reproduce");
    expect(html).toContain("Neither the name of the Xiph.Org Foundation");
  });

  it("speaks Turkish, with the same names and licence", () => {
    const html = credit("tr");
    const words = textContent(parseMarkup(html));
    expect(words).toContain("Yapay zekâlı gürültü engelleme");
    expect(words).toContain("RNNoise");
    expect(words).toContain("nnnoiseless");
    expect(byRole(html, "region", "G\u00fcr\u00fclt\u00fc engelleme")).not.toBeNull();
    expect(byRole(html, "button", "RNNoise lisans\u0131")).not.toBeNull();
    expect(words).toContain("(BSD-3-Clause)");
    expect(html).toContain("Copyright (c) 2020, Joe Neeman");
  });
});
