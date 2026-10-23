import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole } from "../../test/markup";

import { ProfilePhotoEditor } from "./ProfilePhotoEditor";

const ACCOUNT = "a".repeat(64);

function render(
  props: Partial<Parameters<typeof ProfilePhotoEditor>[0]> = {},
  locale: "en" | "tr" = "en",
): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ProfilePhotoEditor
        accountId={ACCOUNT}
        name="Deniz"
        hasPhoto={false}
        hint="Friends see it."
        onChange={async () => ({ ok: true })}
        {...props}
      />
    </I18nProvider>,
  );
}

describe("the profile photo control", () => {
  it("offers Choose photo and a hint when there is no photo, and nothing to remove", () => {
    const html = render();
    expect(html).toContain("Profile photo");
    expect(html).toContain("Choose photo");
    expect(html).not.toContain("Change photo");
    expect(html).not.toContain("Remove photo");
    expect(html).toContain("Friends see it.");
    expect(byRole(html, "img", "Deniz")).not.toBeNull();
  });

  it("offers Change photo and Remove photo when there is one", () => {
    const html = render({ hasPhoto: true });
    expect(html).toContain("Change photo");
    expect(html).toContain("Remove photo");
    expect(html).not.toContain("Choose photo");
  });

  it("is only buttons and a spoken status while the photo is kept for a profile not saved yet", () => {
    const html = render({ hasPhoto: true, deferred: true });
    expect(html).not.toContain('data-scope="avatar"');
    expect(byRole(html, "group", "Profile photo")).not.toBeNull();
    expect(html).toContain("Change photo");
    expect(html).toContain("Remove photo");
    // The status is there for a screen reader and drawn nowhere.
    expect(html).toMatch(/class="hub-visually-hidden hub-has-scope hub-scope-visually-hidden hub-has-part hub-part-root"[^>]*><span role="status">Friends see it\./u);
  });

  it("tells the reader when the change reaches others later: offline", () => {
    const html = render({ offline: true });
    expect(html).toContain("You&#x27;re offline. The photo is shared when you&#x27;re back.");
  });

  it("disables both controls and says why when the photo cannot change now", () => {
    const html = render({ hasPhoto: true, blockedReason: "Your profile is being saved." });
    expect(html).toContain("Your profile is being saved.");
    expect(html).not.toContain("Friends see it.");
    // Every button of the control is disabled, the file input's trigger included.
    const buttons = html.match(/<button[^>]*>/gu) ?? [];
    expect(buttons.length).toBeGreaterThanOrEqual(2);
    for (const button of buttons) expect(button).toContain("disabled");
  });

  it("is translated", () => {
    const html = render({ hasPhoto: true }, "tr");
    expect(html).toContain("Profil fotoğrafı");
    expect(html).toContain("Fotoğrafı değiştir");
    expect(html).toContain("Fotoğrafı kaldır");
  });
});
