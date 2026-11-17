import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { ScopedRemovedMemberNotice } from "./ScopedRemovedMemberNotice";

function render(shown: boolean, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedRemovedMemberNotice shown={shown} />
    </I18nProvider>,
  );
}

describe("the removed-member channel notice", () => {
  it("shows the quiet line on a channel whose read carries the flag", () => {
    const html = render(true);
    expect(html).toContain("A removed member may still read new messages here until an admin is online.");
    expect(html).toContain('data-part="removed-member-notice"');
  });

  it("shows nothing without the flag", () => {
    expect(render(false)).toBe("");
  });

  it("speaks Turkish when the look does", () => {
    expect(render(true, "tr")).toContain(
      "Bir yönetici çevrimiçi olana kadar, çıkarılan bir üye buradaki yeni mesajları okuyabilir.",
    );
  });
});
