import { describe, expect, it } from "vitest";

import privacy from "./SettingsPrivacySection.tsx?raw";
import profile from "./SettingsProfileSection.tsx?raw";
import row from "./RecoveryWordsRow.tsx?raw";

describe("where the recovery words entry lives", () => {
  it("is the last item of Settings > Privacy, under every tab, and no longer on the Profile page", () => {
    expect(profile).not.toContain("RecoveryWordsRow");
    const tabs = privacy.indexOf("</SettingsTabs>") === -1 ? privacy.indexOf("      />\n      <SettingsGroup>") : privacy.indexOf("</SettingsTabs>");
    expect(privacy.indexOf("<RecoveryWordsRow")).toBeGreaterThan(tabs);
    expect(privacy.indexOf("</SettingsPage>")).toBeGreaterThan(privacy.indexOf("<RecoveryWordsRow"));
  });

  it("wears a danger icon and still asks for the password before showing anything", () => {
    expect(row).toContain("ShieldAlert");
    expect(row).toContain('variant="danger"');
    expect(row).toContain("askPassword");
    expect(row).toContain("revealRecoveryWordsSteps");
  });
});
