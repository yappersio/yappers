import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import {
  DEFAULT_NOTIFICATION_PREFERENCES,
  type NotificationPreferences,
} from "../../app/notifications/notificationPreferences";
import {
  DEFAULT_UI_SOUND_PREFERENCES,
  type UISoundPreferences,
} from "../../app/sounds/uiSoundPreferences";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, isChecked } from "../../test/markup";
import { SettingsNotificationsView } from "./SettingsNotificationsSection";

/** The page splits into Alerts and Sounds tabs (`?tab=`); both are rendered and read as one. */
function render(
  preferences: NotificationPreferences,
  locale: "en" | "tr" = "en",
  interfaceSounds: UISoundPreferences = DEFAULT_UI_SOUND_PREFERENCES,
) {
  return ["alerts", "sounds"]
    .map((tab) =>
      renderToStaticMarkup(
        <MemoryRouter initialEntries={[`/settings/notifications?tab=${tab}`]}>
          <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
            <SettingsNotificationsView
              preferences={preferences}
              onUpdate={() => undefined}
              onPlay={() => undefined}
              interfaceSounds={interfaceSounds}
              onUpdateInterfaceSounds={() => undefined}
              onPlayInterfaceSound={() => undefined}
            />
          </I18nProvider>
        </MemoryRouter>,
      ),
    )
    .join("");
}

const preferences = (overrides: Partial<NotificationPreferences> = {}): NotificationPreferences => ({
  ...DEFAULT_NOTIFICATION_PREFERENCES,
  ...overrides,
});

const interfaceSounds = (overrides: Partial<UISoundPreferences> = {}): UISoundPreferences => ({
  ...DEFAULT_UI_SOUND_PREFERENCES,
  ...overrides,
});

describe("the Notifications settings section", () => {
  it("is a page with a title and its groups, without a scope label", () => {
    const html = render(preferences());
    expect(byRole(html, "heading", "Notifications")).not.toBeNull();
    expect(html).not.toContain("This device");
    expect(html).toContain("Show desktop notifications");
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

  it("has an interface sounds group: on by default, with a volume of its own, and click sounds off", () => {
    const html = render(preferences());
    expect(html).toContain("Interface sounds");
    expect(isChecked(html, "Play interface sounds")).toBe(true);
    expect(isChecked(html, "Play click sounds on buttons")).toBe(false);
    const slider = byRole(html, "slider", "Interface volume");
    expect(slider?.attrs["aria-valuenow"]).toBe("70");
    expect(slider?.attrs["aria-valuetext"]).toBe("70%");
    const changed = render(preferences(), "en", interfaceSounds({ uiSounds: false, clickSounds: true, volume: 20 }));
    expect(isChecked(changed, "Play interface sounds")).toBe(false);
    expect(isChecked(changed, "Play click sounds on buttons")).toBe(true);
    expect(byRole(changed, "slider", "Interface volume")?.attrs["aria-valuenow"]).toBe("20");
  });

  it("keeps the interface volume apart from the notification sounds' volume", () => {
    const html = render(preferences({ volume: 35 }), "en", interfaceSounds({ volume: 80 }));
    expect(byRole(html, "slider", "Volume")?.attrs["aria-valuenow"]).toBe("35");
    expect(byRole(html, "slider", "Interface volume")?.attrs["aria-valuenow"]).toBe("80");
  });

  it("puts the interface volume and the click switch out of reach while the interface sounds are off", () => {
    const on = render(preferences());
    expect(byRole(on, "slider", "Interface volume")?.attrs["aria-disabled"]).toBeUndefined();
    expect(byRole(on, "switch", "Play click sounds on buttons")?.attrs.disabled).toBeUndefined();
    const off = render(preferences(), "en", interfaceSounds({ uiSounds: false }));
    expect(byRole(off, "slider", "Interface volume")?.attrs["aria-disabled"]).toBe("true");
    expect(byRole(off, "switch", "Play click sounds on buttons")?.attrs.disabled).toBeDefined();
    expect(byRole(off, "switch", "Play interface sounds")?.attrs.disabled).toBeUndefined();
    // The notification sounds do not depend on them.
    expect(byRole(off, "slider", "Volume")?.attrs["aria-disabled"]).toBeUndefined();
  });

  it("says that Do Not Disturb leaves the interface sounds on", () => {
    const html = render(preferences({ doNotDisturb: true }));
    expect(isChecked(html, "Do Not Disturb")).toBe(true);
    expect(isChecked(html, "Play interface sounds")).toBe(true);
    expect(byRole(html, "switch", "Play interface sounds")?.attrs.disabled).toBeUndefined();
    expect(html).toContain("Interface sounds and unread counts stay");
  });

  it("keeps notification controls without a redundant Space-menu tutorial", () => {
    const html = render(preferences());
    expect(html).not.toContain("Set a Space&#x27;s notifications from its menu");
    expect(byRole(html, "switch", "Show desktop notifications")).not.toBeNull();
    expect(byRole(html, "slider", "Volume")?.attrs["aria-valuenow"]).toBe("70");
  });

  it("speaks Turkish, with none of the English left", () => {
    const html = render(preferences(), "tr");
    expect(byRole(html, "heading", "Bildirimler")).not.toBeNull();
    expect(isChecked(html, "Masa\u{fc}st\u{fc} bildirimleri")).toBe(true);
    expect(isChecked(html, "Rahats\u{131}z Etme")).toBe(false);
    expect(byRole(html, "slider", "Ses d\u{fc}zeyi")?.attrs["aria-valuetext"]).toBe("%70");
    expect(html).not.toContain("Do Not Disturb");
    expect(html).not.toContain("Show desktop notifications");
    expect(html).toContain("Aray\u{fc}z sesleri");
    expect(isChecked(html, "Aray\u{fc}z seslerini \u{e7}al")).toBe(true);
    expect(byRole(html, "slider", "Aray\u{fc}z ses d\u{fc}zeyi")?.attrs["aria-valuetext"]).toBe("%70");
    expect(html).not.toContain("Interface");
  });
});
