// The themes (cuelume 0.2.4, MIT, (c) 2026 Daniel Belyi; see `recipes.ts`): finished materials for
// the same cues. A theme changes how a cue sounds, never what it means, so every theme carries
// every cue.

import { BUBBLE_THEME } from "./bubble";
import { MECH_THEME } from "./mech";
import { PRESS_THEME } from "./press";
import { DEFAULT_THEME, type Theme } from "./recipes";

export const THEMES = {
  default: DEFAULT_THEME,
  mech: MECH_THEME,
  bubble: BUBBLE_THEME,
  press: PRESS_THEME,
} satisfies Record<string, Theme>;

export type ThemeName = keyof typeof THEMES;
