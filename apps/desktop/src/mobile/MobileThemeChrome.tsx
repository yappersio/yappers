import { useStore } from "zustand";
import { appliedAppearanceStore } from "../shared/theme/applyAppearance";
import { SkylineArt } from "../shared/experiences/pixel/decor/ShellLayout";
import "./MobileThemeChrome.css";

/** The desktop experience's artwork, fitted around the mobile header's controls. */
export function MobileThemeChrome() {
  const experience = useStore(appliedAppearanceStore, state => state.effective.experience);
  return experience === "pixel" ? <div className="mobile-city-chrome" aria-hidden="true"><SkylineArt /></div> : null;
}
