import { describe, expect, it } from "vitest";

import {
  isSettingsSectionId,
  settingsGroupIds,
  settingsSectionIds,
  settingsSectionsOf,
  SETTINGS_SECTIONS,
} from "./settingsSections";

describe("settingsSections", () => {
  it("lists every section exactly once, each with a distinct icon", () => {
    expect(SETTINGS_SECTIONS.map((section) => section.id)).toEqual([...settingsSectionIds]);
    expect(new Set(SETTINGS_SECTIONS.map((section) => section.id)).size).toBe(
      settingsSectionIds.length,
    );
    expect(new Set(SETTINGS_SECTIONS.map((section) => section.icon)).size).toBe(
      SETTINGS_SECTIONS.length,
    );
  });

  it("groups every section under one of the four groups, none empty", () => {
    for (const group of settingsGroupIds) {
      expect(settingsSectionsOf(group).length).toBeGreaterThan(0);
    }
    const grouped = settingsGroupIds.flatMap((group) => settingsSectionsOf(group));
    expect(grouped.map((section) => section.id).sort()).toEqual(
      [...settingsSectionIds].sort(),
    );
  });

  it("recognizes only the known section ids", () => {
    for (const id of settingsSectionIds) {
      expect(isSettingsSectionId(id)).toBe(true);
    }
    expect(isSettingsSectionId("general")).toBe(false);
    expect(isSettingsSectionId("desktop")).toBe(false);
    expect(isSettingsSectionId(undefined)).toBe(false);
    expect(isSettingsSectionId("not-a-section")).toBe(false);
  });
});
