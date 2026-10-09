import { useStore } from "zustand";
import { useLayoutEffect } from "react";
import { appliedAppearanceStore } from "../shared/theme/applyAppearance";
import { useMobileSlot } from "../shared/theme/mobileKit";
import "./MobileThemeChrome.css";

/** The look's band behind the app bar, else a bounded signature detail; never a second page header. */
export function MobileThemeChrome() {
  const experience = useStore(appliedAppearanceStore, state => state.effective.experience);
  useLayoutEffect(() => { const frame = requestAnimationFrame(() => window.dispatchEvent(new Event("hub:mobile-chrome-ready"))); return () => cancelAnimationFrame(frame); }, [experience]);
  const HeaderArt = useMobileSlot("MobileHeaderArt");
  if (HeaderArt !== null) return <div className="mobile-header-art" aria-hidden="true"><HeaderArt /></div>;
  return <div className="mobile-header-detail" data-look={experience} aria-hidden="true"><i/><i/><i/></div>;
}
