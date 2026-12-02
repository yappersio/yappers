import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type {
  ActivityCatalogEntry,
  ActivitySettings,
  ActivityStatusView,
} from "../../bridge/activityStatusBridge";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, isChecked } from "../../test/markup";
import { ActivitySettingsView } from "./SettingsActivitySection";

const OFF: ActivitySettings = {
  enabled: false,
  shareWith: "everyone",
  spaceIds: [],
  hiddenApps: [],
  shareMusic: true,
  customApps: [],
};

const ON: ActivitySettings = { ...OFF, enabled: true };

const CATALOG: ActivityCatalogEntry[] = [
  { key: "game.cs2", name: "Counter-Strike 2", kind: "playing" },
  { key: "app.vscode", name: "Visual Studio Code", kind: "using" },
];

const STATUS: ActivityStatusView = {
  enabled: true,
  checkedAtMs: 1_800_000_000_000,
  activity: { kind: "playing", name: "Counter-Strike 2", startedAtMs: 1_800_000_000_000 },
};

function render(settings: ActivitySettings, status: ActivityStatusView | null = null, locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ActivitySettingsView
        accountId={"a".repeat(64)}
        settings={settings}
        saving={false}
        status={status}
        catalog={CATALOG}
        catalogError={false}
        onChange={() => undefined}
        onCheck={() => undefined}
      />
    </I18nProvider>,
  );
}

describe("the activity settings", () => {
  it("is off by default and says exactly what leaves the device", () => {
    const html = render(OFF);
    expect(isChecked(html, "Share what I'm doing")).toBe(false);
    expect(html).toContain("Only the matched app name, its kind and when it started leave this device.");
    expect(html).not.toContain("Everyone I share presence with");
    expect(html).not.toContain("Live preview");
  });

  it("shows the audience, music, hidden apps and live preview when it is on", () => {
    const html = render(ON, STATUS);
    expect(isChecked(html, "Share what I'm doing")).toBe(true);
    expect(html).toContain("Everyone I share presence with");
    expect(html).toContain("Friends only");
    expect(html).toContain("Chosen Spaces");
    expect(html).toContain("Show music");
    expect(html).toContain("Hidden apps");
    expect(html).toContain("Live preview");
    expect(html).toContain("Playing Counter-Strike 2");
    expect(html).toContain("Checked");
  });

  it("says nothing is shared instead of inventing an activity", () => {
    const html = render(ON, { ...STATUS, activity: undefined });
    expect(html).toContain("Nothing right now.");
    expect(html).not.toContain("Playing Counter-Strike 2");
  });

  it("uses the chosen Spaces picker only for that audience", () => {
    const html = render({ ...ON, shareWith: "spaces" });
    expect(html).toContain("Choose Spaces");
    const everyone = render(ON);
    expect(everyone).not.toContain("Choose Spaces");
  });

  it("speaks Turkish, with none of the English left", () => {
    const html = render({ ...ON, enabled: true }, STATUS, "tr");
    expect(html).toContain("Ne yaptığımı paylaş");
    expect(html).toContain("Counter-Strike 2 oynuyor");
    expect(html).not.toContain("Share what I'm doing");
  });

  it("keeps the add-app form behind a disclosure", () => {
    const html = render(ON);
    expect(byRole(html, "button", "Your apps (0)")).not.toBeNull();
    expect(html).toContain('data-scope="disclosure" data-part="root" data-state="closed"');
  });
});
