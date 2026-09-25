// The effective look is derived, never stored (design-system 2.3): `auto`
// follows Windows' app mode, which `prefers-color-scheme` reports. Hub does
// not read the clock or location; "day" means Windows light mode.

import type { LookId } from "../../shared/theme/experiences";
import type { LookSelection } from "./appearanceSchema";

export function resolveLook(selection: LookSelection, prefersDark: boolean): LookId {
  if (selection.kind === "fixed") return selection.look;
  return prefersDark ? selection.night : selection.day;
}
