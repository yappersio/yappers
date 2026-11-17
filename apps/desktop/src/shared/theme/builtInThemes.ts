// The five Threshold presets are built-in data themes now, not a second colour
// mechanism: each file is a complete theme on the terminal base, generated
// from the same two-colour model the look itself uses. The Appearance page
// shows them as starting points; selecting one journeys through the same
// preview/Keep/Cancel path as an imported file.

import classic from "./presets/terminal-classic.json";
import amber from "./presets/terminal-amber.json";
import phosphor from "./presets/terminal-phosphor.json";
import ice from "./presets/terminal-ice.json";
import inverted from "./presets/terminal-inverted.json";
import type { ThemeFile } from "./themeData";

export type BuiltInThemeId = "classic" | "amber" | "phosphor" | "ice" | "inverted";

export interface BuiltInTheme {
  readonly id: BuiltInThemeId;
  readonly theme: ThemeFile;
}

export const BUILT_IN_THEMES: readonly BuiltInTheme[] = [
  { id: "classic", theme: classic as ThemeFile },
  { id: "amber", theme: amber as ThemeFile },
  { id: "phosphor", theme: phosphor as ThemeFile },
  { id: "ice", theme: ice as ThemeFile },
  { id: "inverted", theme: inverted as ThemeFile },
];
