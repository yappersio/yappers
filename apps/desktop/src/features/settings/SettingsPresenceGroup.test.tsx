import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { PresenceSettings } from "../../bridge/scopedPresenceBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, isChecked } from "../../test/markup";

import type { PresenceSaveFailure, PresenceSettingsPhase } from "./presenceSettingsStore";
import { PresenceSettingsView } from "./SettingsPresenceGroup";
import { SettingsPrivacySection } from "./SettingsPrivacySection";

const BOTH_ON: PresenceSettings = { shareStatus: true, typingIndicators: true };
const HIDDEN: PresenceSettings = { shareStatus: false, typingIndicators: true };

interface Shown {
  phase?: PresenceSettingsPhase;
  settings?: PresenceSettings | null;
  pending?: PresenceSettings | null;
  saveFailure?: PresenceSaveFailure | null;
}

function render(shown: Shown = {}, locale: "en" | "tr" = "en"): string {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <PresenceSettingsView
        phase={shown.phase ?? "ready"}
        settings={shown.settings === undefined ? BOTH_ON : shown.settings}
        pending={shown.pending ?? null}
        saveFailure={shown.saveFailure ?? null}
        onChange={() => undefined}
        onRetry={() => undefined}
      />
    </I18nProvider>,
  );
}

describe("the presence settings group", () => {
  it("is a device group with the two choices, as they are set", () => {
    const html = render();
    expect(html).toContain("Presence &amp; typing");
    expect(html).toContain("Kept on this device only");
    expect(isChecked(html, "Show when I'm online")).toBe(true);
    expect(isChecked(html, "Typing indicators")).toBe(true);
    const changed = render({ settings: { shareStatus: false, typingIndicators: false } });
    expect(isChecked(changed, "Show when I'm online")).toBe(false);
    expect(isChecked(changed, "Typing indicators")).toBe(false);
  });

  it("says what each choice does, and that direct connections can still be told", () => {
    const html = render();
    expect(html).toContain("they see it as offline and are not told when it was last seen");
    expect(html).toContain("this device neither sends nor shows typing");
    expect(html).toContain("directly connected to can still tell that it is connected");
  });

  it("shows the choice being saved, its own switch busy meanwhile", () => {
    const html = render({ settings: BOTH_ON, pending: HIDDEN });
    expect(isChecked(html, "Show when I'm online")).toBe(false);
    expect(byRole(html, "switch", "Show when I'm online")?.attrs["aria-busy"]).toBe("true");
    expect(byRole(html, "switch", "Typing indicators")?.attrs["aria-busy"]).toBeUndefined();
    const settled = render({ settings: HIDDEN });
    expect(byRole(settled, "switch", "Show when I'm online")?.attrs["aria-busy"]).toBeUndefined();
  });

  it("shows a spinner while the settings are read, with no switches to guess at", () => {
    for (const phase of ["idle", "loading"] as const) {
      const html = render({ phase, settings: null });
      expect(html).toContain("Loading");
      expect(byRole(html, "switch")).toBeNull();
    }
  });

  it("says the settings could not be read, and offers to read them again", () => {
    const html = render({ phase: "error", settings: null });
    expect(html).toContain("Presence settings unavailable");
    expect(html).toContain("could not be read");
    expect(byRole(html, "button", "Retry")).not.toBeNull();
    expect(byRole(html, "switch")).toBeNull();
    expect(byRole(html, "alert")).not.toBeNull();
  });

  it("tells a save that failed by what it left this device doing", () => {
    const applied = render({ saveFailure: "applied" });
    expect(applied).toContain("That change was not saved");
    expect(applied).toContain("applies until Yappers restarts");
    expect(applied).toContain('data-tone="warning"');
    const unchanged = render({ saveFailure: "unchanged" });
    expect(unchanged).toContain("Nothing was changed.");
    expect(unchanged).toContain('data-tone="error"');
    const unknown = render({ saveFailure: "unknown" });
    expect(unknown).toContain("may not show what this device does now");
    expect(render()).not.toContain("That change was not saved");
  });

  it("speaks Turkish, with none of the English left", () => {
    const html = render({}, "tr");
    expect(isChecked(html, "\u00c7evrimi\u00e7i oldu\u011fumu g\u00f6ster")).toBe(true);
    expect(isChecked(html, "Yaz\u0131yor g\u00f6stergesi")).toBe(true);
    expect(html).not.toContain("Show when I");
    expect(html).not.toContain("Typing indicators");
    const failed = render({ saveFailure: "applied" }, "tr");
    expect(failed).toContain("Bu de\u011fi\u015fiklik kaydedilemedi");
    expect(failed).not.toContain("not saved");
  });

  it("is the first group of Settings > Privacy, before its statements", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <SettingsPrivacySection accountId={"a".repeat(64)} />
      </I18nProvider>,
    );
    expect(html.indexOf("Presence &amp; typing")).toBeGreaterThan(-1);
    expect(html.indexOf("Presence &amp; typing")).toBeLessThan(html.indexOf("Your IP address"));
    expect(html).toContain("Identity &amp; privacy");
  });
});
