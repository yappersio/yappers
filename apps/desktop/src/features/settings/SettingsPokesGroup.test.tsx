import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";

import { SettingsPokesGroup } from "./SettingsPokesGroup";

function render(locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <SettingsPokesGroup />
    </I18nProvider>,
  );
}

describe("Settings > Privacy > Receive pokes", () => {
  it("offers an off-by-default switch with its explanation", () => {
    const html = render();
    expect(html).toContain("Receive pokes");
    expect(html).toContain("Friends can then nudge you while you are both online");
    expect(html).toContain("Turn on to poke friends who have it on too.");
    expect(html).toContain('role="switch"');
  });

  it("speaks Turkish", () => {
    expect(render("tr")).toContain("Dürtme al");
  });
});
