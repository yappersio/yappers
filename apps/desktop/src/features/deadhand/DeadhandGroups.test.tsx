import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { DeadhandStatus } from "../../bridge/deadhandBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart, isChecked } from "../../test/markup";
import { SettingsPrivacySection } from "../settings/SettingsPrivacySection";
import { DeadhandView, type DeadhandViewProps } from "./DeadhandGroups";

type Locale = "en" | "tr";

const DAY_MS = 24 * 60 * 60 * 1_000;

const OFF: DeadhandStatus = {
  available: true,
  panicShortcut: null,
  duressSet: false,
  inactivityDays: null,
  lastUnlockedAtMs: null,
  wipeDueAtMs: null,
  recoveryWordsAvailable: true,
  seq: 1,
};

const ALL_ON: DeadhandStatus = {
  ...OFF,
  panicShortcut: "Control+Alt+KeyP",
  duressSet: true,
  inactivityDays: 30,
  lastUnlockedAtMs: Date.UTC(2026, 8, 1, 12, 0),
  wipeDueAtMs: Date.UTC(2026, 8, 1, 12, 0) + 30 * DAY_MS,
};

function render(overrides: Partial<DeadhandViewProps> = {}, locale: Locale = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <DeadhandView
        status={OFF}
        unreadable={false}
        shortcut="off"
        notice={null}
        onOpen={() => undefined}
        onRetry={() => undefined}
        onRetryShortcut={() => undefined}
        {...overrides}
      />
    </I18nProvider>,
  );
}

const SWITCHES = {
  panic: "Wipe this device with a shortcut",
  duress: "Wipe this device with a second password",
  inactivity: "Wipe this device after time away",
} as const;

describe("Settings > Privacy > Panic and deadhand, with an app password", () => {
  it("says what a wipe deletes, what it does not reach, and how the account comes back", () => {
    const html = render();
    expect(html).toContain("Panic and deadhand");
    expect(html).toContain("A wipe cannot be undone");
    expect(html).toContain("account keys, messages, Space histories, files, caches, settings and logs");
    expect(html).toContain("ends any call or transfer");
    // Other people keep their copies; the other devices are not told; only the words or a device bring it back.
    expect(html).toContain("Other people keep their copies");
    expect(html).toContain("your other devices are not told");
    expect(html).toContain("only your recovery words, or another device of your account");
    // The store is not encrypted on disk, so a solid-state drive may keep readable remnants.
    expect(html).toContain("not encrypted on disk");
    expect(html).toContain("solid-state drive");
    // Per-device settings, never the account's.
    expect(html).toContain("These settings belong to this device");
    expect(html).not.toContain("Set an app password first");
  });

  it("offers each trigger as a switch, off with nothing more to set", () => {
    const html = render();
    for (const label of Object.values(SWITCHES)) {
      expect(byRole(html, "switch", label)).not.toBeNull();
      expect(isChecked(html, label)).toBe(false);
      expect(byRole(html, "switch", label)?.attrs.disabled).toBeUndefined();
    }
    expect(byRole(html, "button", "Change shortcut")).toBeNull();
    expect(byRole(html, "button", "Change duress password")).toBeNull();
    expect(byRole(html, "button", "Change period")).toBeNull();
  });

  it("shows the shortcut, the duress password and the period once they are on, each with its change", () => {
    const html = render({ status: ALL_ON, shortcut: "registered" });
    for (const label of Object.values(SWITCHES)) expect(isChecked(html, label)).toBe(true);
    // The keys as caps.
    expect(html).toContain("Ctrl");
    expect(html).toContain("Alt");
    expect(byRole(html, "button", "Change shortcut")).not.toBeNull();
    expect(html).toContain("Works in every app.");
    expect(html).toContain("Set. Yappers does not show it again.");
    expect(byRole(html, "button", "Change duress password")).not.toBeNull();
    // The period, the day it wipes, and the plain word that the clock can defeat it.
    expect(html).toContain("30 days");
    expect(html).toContain("unless you unlock Yappers before then");
    expect(html).toContain("Moving this computer&#x27;s clock back can defeat it.");
    expect(byRole(html, "button", "Change period")).not.toBeNull();
  });

  it("says what the deadhand does not promise about the duress password: nothing tells them apart", () => {
    const html = render({ status: ALL_ON });
    expect(html).toContain("wipes this device without a word");
    expect(html).toContain("nothing tells them apart");
  });

  it("warns when the system would not give the shortcut, with a retry, and never says it works", () => {
    const html = render({ status: ALL_ON, shortcut: "unavailable" });
    expect(html).toContain("Yappers could not take this shortcut, so it does nothing right now.");
    expect(html).toContain('data-tone="warning"');
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(html).not.toContain("Works in every app.");
  });

  it("says the shortcut is being got ready while it is", () => {
    expect(render({ status: ALL_ON, shortcut: "starting" })).toContain("Getting the shortcut ready");
  });

  it("tells what the last change did above the groups", () => {
    const html = render({ notice: "The panic shortcut is on." });
    expect(html).toContain("The panic shortcut is on.");
    expect(html).toContain('data-tone="success"');
  });
});

describe("Settings > Privacy > Panic and deadhand, without an app password", () => {
  const NONE: DeadhandStatus = { ...OFF, available: false };

  it("stays off: the switches are disabled and the group says why", () => {
    const html = render({ status: NONE });
    expect(html).toContain("Set an app password first");
    expect(html).toContain("Removing the password turns all of them off.");
    for (const label of Object.values(SWITCHES)) {
      expect(byRole(html, "switch", label)?.attrs.disabled).toBeDefined();
      expect(isChecked(html, label)).toBe(false);
    }
  });
});

describe("Settings > Privacy > Panic and deadhand, before it is known", () => {
  it("shows a spinner, and no switch to act on", () => {
    const html = render({ status: null });
    expect(html).toContain("Loading");
    expect(byRole(html, "switch")).toBeNull();
  });

  it("says the settings could not be read, with a retry, and turns nothing on", () => {
    const html = render({ status: null, unreadable: true });
    expect(html).toContain("Yappers could not read these settings");
    expect(html).toContain("Nothing was changed.");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(byRole(html, "switch")).toBeNull();
  });
});

describe("in Turkish", () => {
  it("speaks Turkish, with none of the English left", () => {
    const html = render({ status: ALL_ON, shortcut: "registered" }, "tr");
    expect(html).toContain("Panik ve \u00f6l\u00fc adam anahtar\u0131");
    expect(html).toContain("Silme geri al\u0131namaz");
    expect(html).toContain("Panik k\u0131sayolu");
    expect(html).toContain("Bask\u0131 parolas\u0131");
    expect(html).toContain("30 g\u00fcn");
    expect(html).not.toContain("A wipe cannot be undone");
    expect(html).not.toContain("Change shortcut");
    const off = render({ status: { ...OFF, available: false } }, "tr");
    expect(off).toContain("\u00d6nce bir uygulama parolas\u0131 belirle");
    expect(off).not.toContain("Set an app password first");
  });
});

describe("the Privacy section", () => {
  it("places the panic and deadhand group after the app password and before its statements", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <SettingsPrivacySection accountId={"a".repeat(64)} />
      </I18nProvider>,
    );
    const password = html.indexOf("App password");
    const deadhand = html.indexOf("Panic and deadhand");
    const statements = html.indexOf("Your IP address");
    expect(password).toBeGreaterThan(-1);
    expect(deadhand).toBeGreaterThan(password);
    expect(statements).toBeGreaterThan(deadhand);
    expect(hasPart(html, "settings-page", "callout-list")).toBe(true);
  });
});
