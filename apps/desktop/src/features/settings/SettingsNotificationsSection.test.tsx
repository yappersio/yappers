import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import {
  DEFAULT_NOTIFICATION_PREFERENCES,
  type NotificationPreferences,
} from "../../app/notifications/notificationPreferences";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, isChecked } from "../../test/markup";
import { SettingsNotificationsView } from "./SettingsNotificationsSection";

function render(preferences: NotificationPreferences, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <SettingsNotificationsView preferences={preferences} onUpdate={() => undefined} onPlay={() => undefined} />
    </I18nProvider>,
  );
}

const preferences = (overrides: Partial<NotificationPreferences> = {}): NotificationPreferences => ({
  ...DEFAULT_NOTIFICATION_PREFERENCES,
  ...overrides,
});

describe("the Notifications settings section", () => {
  it("is a device page with a title, a description and its groups", () => {
    const html = render(preferences());
    expect(byRole(html, "heading", "Notifications")).not.toBeNull();
    expect(html).toContain("This device");
    expect(html).toContain("Desktop notifications");
    expect(html).toContain("Sounds");
    expect(hasPart(html, "settings-page", "root")).toBe(true);
  });

  it("shows the switches as they are set", () => {
    const html = render(preferences());
    expect(isChecked(html, "Show desktop notifications")).toBe(true);
    expect(isChecked(html, "Show message content")).toBe(true);
    expect(isChecked(html, "Play notification sounds")).toBe(true);
    expect(isChecked(html, "Do Not Disturb")).toBe(false);
    const changed = render(
      preferences({ desktop: false, showContent: false, sounds: false, doNotDisturb: true }),
    );
    expect(isChecked(changed, "Show desktop notifications")).toBe(false);
    expect(isChecked(changed, "Show message content")).toBe(false);
    expect(isChecked(changed, "Play notification sounds")).toBe(false);
    expect(isChecked(changed, "Do Not Disturb")).toBe(true);
  });

  it("shows the volume", () => {
    const slider = byRole(render(preferences({ volume: 35 })), "slider", "Volume");
    expect(slider?.attrs["aria-valuenow"]).toBe("35");
    expect(slider?.attrs["aria-valuetext"]).toBe("35%");
    expect(slider?.attrs["aria-valuemin"]).toBe("0");
    expect(slider?.attrs["aria-valuemax"]).toBe("100");
  });

  it("puts the volume and the test sound out of reach while the sounds are off, and at zero", () => {
    const on = render(preferences());
    expect(byRole(on, "slider", "Volume")?.attrs["aria-disabled"]).toBeUndefined();
    expect(byRole(on, "button", "Play")?.attrs["aria-disabled"]).toBeUndefined();
    const off = render(preferences({ sounds: false }));
    expect(byRole(off, "slider", "Volume")?.attrs["aria-disabled"]).toBe("true");
    expect(byRole(off, "button", "Play")?.attrs["aria-disabled"]).toBe("true");
    expect(byRole(render(preferences({ volume: 0 })), "button", "Play")?.attrs["aria-disabled"]).toBe("true");
  });

  it("puts the message content switch out of reach while the desktop notifications are off", () => {
    const html = render(preferences({ desktop: false }));
    expect(byRole(html, "switch", "Show message content")?.attrs.disabled).toBeDefined();
    expect(byRole(html, "switch", "Show desktop notifications")?.attrs.disabled).toBeUndefined();
    expect(byRole(render(preferences()), "switch", "Show message content")?.attrs.disabled).toBeUndefined();
  });

  it("explains where a Space or a channel is muted", () => {
    expect(render(preferences())).toContain("Mute a Space from its menu in your list of Spaces");
  });

  it("speaks Turkish, with none of the English left", () => {
    const html = render(preferences(), "tr");
    expect(byRole(html, "heading", "Bildirimler")).not.toBeNull();
    expect(isChecked(html, "Masa\u{fc}st\u{fc} bildirimlerini g\u{f6}ster")).toBe(true);
    expect(isChecked(html, "Rahats\u{131}z Etme")).toBe(false);
    expect(byRole(html, "slider", "Ses d\u{fc}zeyi")?.attrs["aria-valuetext"]).toBe("%70");
    expect(html).not.toContain("Do Not Disturb");
    expect(html).not.toContain("Show desktop notifications");
  });
});
