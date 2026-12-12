// Horizon's Home hero and voice floor on the phone (design-system 4.4.1 "HomeHero", "Voice pods").
// The hero is a rounded band of your Home place's world around its horizon, the limb across it
// and the greeting. The voice floor is the desktop's: an atmosphere glow where the tiles stand and a thin sunlit horizon
// bowing under them. Both are still.

import type { MobileSlotProps } from "../../../theme/mobileKit";
import { HeroBand } from "./world";

export function HomeHero({ place, children }: MobileSlotProps["MobileHomeHero"]) {
  return (
    <section data-scope="horizon-mobile" data-part="hero" className="mobile-horizon-hero">
      <div className="mobile-horizon-hero-art" aria-hidden="true">
        <HeroBand place={place} />
        <svg className="mobile-horizon-hero-limb" viewBox="0 0 100 20" preserveAspectRatio="none" focusable="false">
          <path className="mobile-horizon-air" d="M -4 20 Q 50 4 104 20" vectorEffect="non-scaling-stroke" />
          <path className="mobile-horizon-line" d="M -4 20 Q 50 4 104 20" vectorEffect="non-scaling-stroke" />
        </svg>
        <div className="mobile-horizon-hero-shade" />
      </div>
      <div className="mobile-horizon-hero-content">{children}</div>
    </section>
  );
}

export function VoiceStage(_props: MobileSlotProps["MobileVoiceStage"]) {
  return (
    <div data-scope="horizon-mobile" data-part="voice-floor" className="mobile-horizon-voice-floor">
      <div className="mobile-horizon-voice-glow" />
      <svg className="mobile-horizon-voice-limb" viewBox="0 0 100 40" preserveAspectRatio="none" focusable="false">
        <path className="mobile-horizon-line" d="M -10 34 Q 50 6 110 34" vectorEffect="non-scaling-stroke" />
      </svg>
    </div>
  );
}
