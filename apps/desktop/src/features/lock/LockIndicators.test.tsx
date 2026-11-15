import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { LockIndicatorsView } from "./LockIndicators";

function render(indicators: Parameters<typeof LockIndicatorsView>[0]["indicators"], locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <LockIndicatorsView indicators={indicators} />
    </I18nProvider>,
  );
}

describe("the lock screen's living indicators (#171)", () => {
  it("shows a pulse and content-free facts, never a name or a Space name", () => {
    const html = render({ mirroredSpaces: 2, heldBackups: 1, privateMode: false });
    expect(html).toContain("Yappers is active");
    expect(html).toContain("Mirroring 2 Spaces");
    expect(html).toContain("Holding 1 friend&#x27;s backup");
    expect(html).toContain("Standard connection");
    expect(html).toContain("hub-part-pulse");
    expect(html).not.toContain("Club");
    expect(html).not.toContain("Deniz");
  });

  it("says nothing before the first read and follows the mode", () => {
    expect(render(null)).toBe("");
    const html = render({ mirroredSpaces: 0, heldBackups: 0, privateMode: true });
    expect(html).toContain("Private connection");
    expect(html).not.toContain("Mirroring");
    expect(html).not.toContain("Holding");
  });

  it("names one Space and one backup in Turkish too", () => {
    const html = render({ mirroredSpaces: 1, heldBackups: 1, privateMode: true }, "tr");
    expect(html).toContain("1 Space yansıtılıyor");
    expect(html).toContain("1 arkadaşın yedeği tutuluyor");
    expect(html).toContain("Gizli bağlantı");
  });
});
