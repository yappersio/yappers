import { useStore } from "zustand";
import { useLayoutEffect } from "react";
import { appliedAppearanceStore } from "../shared/theme/applyAppearance";
import "./MobileThemeChrome.css";

/** A bounded signature detail inside the solid app bar; never a second page header. */
export function MobileThemeChrome() {
  const experience = useStore(appliedAppearanceStore, state => state.effective.experience);
  useLayoutEffect(() => { const frame = requestAnimationFrame(() => window.dispatchEvent(new Event("hub:mobile-chrome-ready"))); return () => cancelAnimationFrame(frame); }, [experience]);
  return <div className="mobile-header-detail" data-look={experience} aria-hidden="true"><i/><i/><i/></div>;
}
