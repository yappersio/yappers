import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { GAME_ICON_AUTHORS, GAME_ICONS_CREDIT } from "../../shared/ui/icons/game/credits";
import { GAME_ICONS } from "../../shared/ui/icons/game/icons";
import { byRole, parseMarkup, textContent } from "../../test/markup";

import { SettingsIconsCredit } from "./SettingsAboutSection";

function credit(locale: "en" | "tr"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <SettingsIconsCredit />
    </I18nProvider>,
  );
}

/** The credit line's text. */
function creditLine(html: string): string {
  const line = html.slice(html.indexOf('data-part="credit"'));
  return textContent(parseMarkup(`<p ${line.slice(0, line.indexOf("</p>"))}</p>`));
}

describe("the icons credit in About", () => {
  it("credits the artists, the site and the licence the way CC BY 3.0 asks", () => {
    const line = creditLine(credit("en"));
    expect(line.startsWith("Icons by Delapouite, Lorc, Skoll,")).toBe(true);
    expect(line).toContain(`from ${GAME_ICONS_CREDIT.site} (${GAME_ICONS_CREDIT.license})`);
    expect(line).toBe(
      `Icons by ${new Intl.ListFormat("en", { style: "long", type: "conjunction" }).format(
        GAME_ICON_AUTHORS.map((author) => author.name),
      )} from game-icons.net (CC BY 3.0)`,
    );
  });

  it("names every artist of the library, none twice, and only those", () => {
    const line = creditLine(credit("en"));
    for (const { name } of GAME_ICON_AUTHORS) expect(line, name).toContain(name);
    const authors = new Set(Object.values(GAME_ICONS).map((icon) => icon.author));
    expect(new Set(GAME_ICON_AUTHORS.map((author) => author.name))).toEqual(authors);
    expect(new Set(GAME_ICON_AUTHORS.map((author) => author.name)).size).toBe(GAME_ICON_AUTHORS.length);
  });

  it("is headed Icons, with the licence's own text behind a disclosure", () => {
    const html = credit("en");
    expect(byRole(html, "region", "Icons")).not.toBeNull();
    expect(html).toContain("Icon licence (CC BY 3.0)");
    const button = byRole(html, "button", "Icon licence (CC BY 3.0)");
    expect(button?.attrs["aria-expanded"]).toBe("false");
    expect(html).toContain("Icons provided under the Creative Commons 3.0 BY");
    expect(html).toContain("https://game-icons.net");
  });

  it("speaks Turkish, with the same artists, site and licence", () => {
    const line = creditLine(credit("tr"));
    expect(line.startsWith("Simgeler: Delapouite, Lorc, Skoll,")).toBe(true);
    expect(line).toContain(`${GAME_ICONS_CREDIT.site} (${GAME_ICONS_CREDIT.license})`);
    expect(line).toContain(" ve Zajkonur");
    expect(byRole(credit("tr"), "region", "Simgeler")).not.toBeNull();
    expect(credit("tr")).toContain("Simge lisansı (CC BY 3.0)");
  });
});
