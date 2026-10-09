import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { AppLockStatus } from "../../bridge/appLockBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";
import { SettingsPrivacySection } from "../settings/SettingsPrivacySection";
import { AppPasswordView, type AppPasswordViewProps } from "./AppPasswordGroups";

type Locale = "en" | "tr";

const WITH_PASSWORD: AppLockStatus = {
  passwordSet: true,
  locked: false,
  keysSealed: false,
  retryAtMs: null,
  seq: 1,
};

function render(overrides: Partial<AppPasswordViewProps> = {}, locale: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <AppPasswordView
        status={WITH_PASSWORD}
        idleMinutes={15}
        idleSaveFailed={false}
        notice={null}
        onNotice={() => undefined}
        onLock={() => undefined}
        onIdleChange={() => undefined}
        {...overrides}
      />
    </I18nProvider>,
  );
}

const WITHOUT_PASSWORD = { ...WITH_PASSWORD, passwordSet: false };

describe("Settings > Privacy > App password, without a password", () => {
  it("sets one, twice, with a strength hint and a plain warning that there is no reset", () => {
    const html = render({ status: WITHOUT_PASSWORD });
    expect(html).toContain("App password");
    expect(html).toContain("Ask for a password when Yappers starts");
    expect(html).toContain("New password");
    expect(html).toContain("Repeat the password");
    expect(byRole(html, "meter", "Password strength")).not.toBeNull();
    expect(byRole(html, "button", "Set password")).not.toBeNull();
    // The warning: a forgotten password means restoring from the recovery words.
    expect(html).toContain("There is no reset");
    expect(html).toContain("restore your account from its recovery words");
    // One device's password, never the account's.
    expect(html).toContain("This password protects this device only. Your other devices keep their own.");
  });

  it("offers no lock button, change, remove or timeout until there is a password", () => {
    const html = render({ status: WITHOUT_PASSWORD });
    expect(byRole(html, "button", "Lock now")).toBeNull();
    expect(html).not.toContain("Lock automatically");
    expect(html).not.toContain("Change password");
    expect(html).not.toContain("Remove password");
    expect(html).not.toContain("Current password");
  });

  it("tells what the last set or removal did above the group", () => {
    const html = render({ status: WITHOUT_PASSWORD, notice: "The app password was removed." });
    expect(html).toContain("The app password was removed.");
    expect(html).toContain('data-tone="success"');
  });
});

describe("Settings > Privacy > App password, with a password", () => {
  it("locks now, sets the idle timeout, and says what the lock protects and what it does not", () => {
    const html = render();
    expect(byRole(html, "button", "Lock now")).not.toBeNull();
    expect(html).toContain("Lock automatically");
    // The idle timeout is kept per device.
    expect(html).toContain("After 15 minutes");
    expect(html).toContain("Kept on this device.");
    expect(html).toContain("keeps people at your computer out of Yappers");
    expect(html).toContain("does not stop someone who signs in to this computer");
    expect(html).toContain("This password protects this device only.");
  });

  it("shows the idle choice this device holds, and that it could not be saved", () => {
    expect(render({ idleMinutes: 0 })).toContain("Never");
    expect(render({ idleMinutes: 60 })).toContain("After 1 hour");
    expect(render({ idleMinutes: 1 })).toContain("After 1 minute");
    expect(render({ idleSaveFailed: true })).toContain("That choice could not be saved.");
    expect(render()).not.toContain("could not be saved");
  });

  it("changes the password with the current one and the new one twice, and removes it with the current one", () => {
    const html = render();
    expect(html).toContain("Change password");
    expect(html).toContain("New password");
    expect(html).toContain("Repeat the password");
    expect(byRole(html, "button", "Change password")).not.toBeNull();
    expect(html).toContain("Yappers stops asking for a password.");
    expect(byRole(html, "button", "Remove password")?.attrs["data-variant"]).toBe("danger");
    // The current password is asked for by both forms.
    expect(html.match(/Current password/gu)).toHaveLength(2);
    // The set form is gone: there is a password.
    expect(byRole(html, "button", "Set password")).toBeNull();
    expect(html).not.toContain("There is no reset");
  });

  it("shows a spinner, and no form to act on, before the lock is known", () => {
    const html = render({ status: null });
    expect(html).toContain("Loading");
    expect(byRole(html, "button", "Set password")).toBeNull();
    expect(byRole(html, "button", "Lock now")).toBeNull();
  });
});

describe("in Turkish", () => {
  it("speaks Turkish, with none of the English left", () => {
    const off = render({ status: WITHOUT_PASSWORD }, "tr");
    expect(off).toContain("Uygulama parolas\u0131");
    expect(off).toContain("Parola belirle");
    expect(off).toContain("S\u0131f\u0131rlama yok");
    expect(off).not.toContain("Set password");
    const on = render({}, "tr");
    expect(on).toContain("\u015eimdi kilitle");
    expect(on).toContain("15 dakika sonra");
    expect(on).toContain("Parolay\u0131 kald\u0131r");
    expect(on).not.toContain("Lock now");
  });
});

describe("the Privacy section", () => {
  it("places the app password after the presence choices and before its statements", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <SettingsPrivacySection accountId={"a".repeat(64)} />
      </I18nProvider>,
    );
    const presence = html.indexOf("Presence &amp; typing");
    const password = html.indexOf("App password");
    const statements = html.indexOf("Your IP address");
    expect(presence).toBeGreaterThan(-1);
    expect(password).toBeGreaterThan(presence);
    expect(statements).toBeGreaterThan(password);
    expect(hasPart(html, "settings-page", "callout-list")).toBe(true);
  });
});
