// Experiences in the palette (design-system 7.9): "Switch to Relay" for
// every experience but the one on screen. Running one applies the picker
// model's card input and commits, after the palette's exit.

import { EXPERIENCE_IDS } from "../../../shared/theme/experiences";
import type { CommandProvider, CommandResult } from "../types";

export const appearanceProvider: CommandProvider = {
  id: "appearance",
  collect(context, copy) {
    return EXPERIENCE_IDS.filter((experience) => experience !== context.appearance.current).map((experience): CommandResult => ({
      id: `appearance:${experience}`,
      group: "appearance",
      title: copy.appearance.switchTo(context.appearance.names[experience]),
      subtitle: copy.appearance.subtitle,
      keywords: [context.appearance.names[experience], ...copy.appearance.keywords],
      icon: "appearance",
      intent: { kind: "switch-experience", experience },
      sourceRevision: context.sourceRevision,
      safeRecentDestination: false,
    }));
  },
};
