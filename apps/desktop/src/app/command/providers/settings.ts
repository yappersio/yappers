import type { CommandProvider, SettingsSectionId } from "../types";
import { boundedStable, textParts } from "./shared";

const sections: readonly SettingsSectionId[] = [
  "general",
  "profile",
  "appearance",
  "privacy",
  "contribution",
  "desktop",
  "devices",
  "about",
];

export const settingsProvider: CommandProvider = {
  id: "settings",
  maxResults: sections.length,
  collect(context, copy) {
    if (context.mode !== "ready") return [];
    return boundedStable(
      sections.map((section) => ({
        id: `settings:${section}`,
        group: "settings",
        ...textParts(copy.settings[section]),
        icon: "settings",
        intent: {
          kind: "navigate",
          route: { kind: "settings", section },
        },
        sourceRevision: context.sourceRevision,
        safeRecentDestination: true,
      })),
      sections.length,
    );
  },
};
