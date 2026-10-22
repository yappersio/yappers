import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../../i18n/I18nProvider";
import { byRole, describedBy } from "../../../test/markup";
import { ProfileSetup } from "./ProfileSetup";

function render(locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ProfileSetup accountId="account-1" onSnapshot={() => true} />
    </I18nProvider>,
  );
}

describe("profile setup's optional photo", () => {
  it("offers a photo to choose, with nothing to remove before one is chosen", () => {
    const html = render();
    // A group named for the photo, beside the step's own preview card, with the hint spoken.
    expect(byRole(html, "group", "Profile photo")).not.toBeNull();
    expect(html).toContain("Choose photo");
    expect(html).not.toContain("Remove photo");
    expect(html).toContain("Optional. Friends and the people in your Spaces see it.");
    // The picker offers pictures only; the crop dialog reads what it really is.
    expect(html).toContain('accept="image/png,image/jpeg,image/webp,image/gif,image/bmp"');
  });

  it("is translated", () => {
    const html = render("tr");
    expect(byRole(html, "group", "Profil fotoğrafı")).not.toBeNull();
    expect(html).toContain("Fotoğraf seç");
  });
});

describe("profile setup fields", () => {
  it("gives every field a placeholder and a help line that describes it", () => {
    const html = render();
    const name = byRole(html, "textbox", "Display name");
    expect(name?.attrs.placeholder).toBe("Your name or a nickname");
    expect(name?.attrs["aria-required"]).toBe("true");
    // Empty, the name's help line says it is needed to go on; Save stays disabled until then.
    expect(describedBy(html, "textbox", "Display name")).toContain("Add a name to continue.");
    expect(html).not.toContain("Skip for now");
    expect(byRole(html, "textbox", "About")?.attrs.placeholder).toBe("A line about you");
    expect(describedBy(html, "textbox", "About")).toBe("Optional. Your accepted contacts see it.");
    expect(byRole(html, "combobox", "Profile status")?.attrs.placeholder).toBe(
      "Available, busy or your own",
    );
    expect(describedBy(html, "combobox", "Profile status")).toBe(
      "Pick one or type your own, up to 15 characters.",
    );
  });

  it("counts the display name beside its label and marks nothing invalid before a save", () => {
    const html = render();
    expect(html).toMatch(/data-scope="field" data-part="counter"[^>]*>0\/128</);
    expect(html).not.toContain('aria-invalid="true"');
    expect(html).not.toContain('role="alert"');
  });

  it("keeps the privacy note as the card's footnote, in its reserved feedback lines", () => {
    const html = render();
    const feedback = /data-part="feedback" data-lines="2" class="hub-has-scope hub-scope-onboarding-card hub-has-part hub-part-feedback"><p ([^>]*)>([^<]*)</.exec(html);
    expect(feedback?.[1]).toContain('data-part="note"');
    expect(feedback?.[2]).toMatch(/^Display names are not globally unique/);
  });

  it("is translated", () => {
    const html = render("tr");
    expect(byRole(html, "textbox", "Görünen ad")?.attrs.placeholder).toBe(
      "Adın ya da bir takma ad",
    );
    expect(describedBy(html, "textbox", "Hakkında")).toBe(
      "İsteğe bağlı. Arkadaşların görür.",
    );
  });
});
