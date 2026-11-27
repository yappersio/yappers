import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";
import { GIF_PROVIDERS } from "../expressions/gifProviderRegistry";
import type { GifSearchSettingsViewProps } from "./GifSearchSettings";
import { GifSearchSettingsView } from "./GifSearchSettings";

function render(
  props: Partial<GifSearchSettingsViewProps> = {},
  locale: "en" | "tr" | "de" | "es" | "fr" | "pt-BR" = "en",
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <GifSearchSettingsView
        providers={GIF_PROVIDERS}
        providerId="giphy"
        present={false}
        busy={null}
        draft=""
        result={null}
        onProviderChange={() => undefined}
        onDraftChange={() => undefined}
        onTest={() => undefined}
        onRemove={() => undefined}
        {...props}
      />
    </I18nProvider>,
  );
}

describe("the GIF search settings group", () => {
  it("shows the provider list, the masked key field, Test key and no Remove without a key", () => {
    const html = render();
    expect(html).toContain("GIF search");
    expect(byRole(html, "radio", "GIPHY")).not.toBeNull();
    expect(html).toContain('type="password"');
    expect(byRole(html, "button", "Show API key")).not.toBeNull();
    expect(byRole(html, "button", "Test key")).not.toBeNull();
    expect(byRole(html, "button", "Remove key")).toBeNull();
  });

  it("shows Remove key once this account has one", () => {
    const html = render({ present: true });
    expect(byRole(html, "button", "Remove key")).not.toBeNull();
    expect(html).toContain("A key is saved");
  });

  it("will not test an empty key", () => {
    expect(byRole(render(), "button", "Test key")?.attrs["aria-disabled"]).toBe("true");
    expect(byRole(render({ draft: "a-key" }), "button", "Test key")?.attrs["aria-disabled"])
      .toBeUndefined();
  });

  it("tells a test that failed in plain words, as an alert", () => {
    const html = render({
      draft: "a-key",
      result: {
        tone: "error",
        text: "GIPHY didn't accept this key. Check it and try again.",
      },
    });
    expect(byRole(html, "alert")).not.toBeNull();
    expect(html).toContain("didn&#x27;t accept this key");
    expect(html).toContain('data-settings-result="error"');
  });

  it("says where to get a key and that GIPHY sees this device's IP", () => {
    const html = render();
    expect(byRole(html, "button", "developers.giphy.com")).not.toBeNull();
    expect(html).toContain("Get a free key at");
    expect(html).toContain("GIPHY, which sees your IP address");
    expect(html).toContain("never synced or included in backups");
  });

  it("speaks every supported language", () => {
    const titles = {
      tr: "GIF arama",
      de: "GIF-Suche",
      es: "Búsqueda de GIF",
      fr: "Recherche de GIF",
      "pt-BR": "Busca de GIF",
    } as const;
    for (const [locale, title] of Object.entries(titles)) {
      const html = render({}, locale as keyof typeof titles);
      expect(html).toContain(title);
      expect(html).toContain("GIPHY");
      expect(html).not.toContain("GIF search");
    }
  });
});
