import { productSettingsSections } from "../../router/routeDescriptors";
import type { CommandProvider, SettingsSectionId } from "../types";
import { stableById, textParts } from "./shared";

const sections: readonly SettingsSectionId[] = productSettingsSections;

export const settingsProvider: CommandProvider = {
  id: "settings",
  collect(context, copy) {
    return stableById(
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
    );
  },
};
