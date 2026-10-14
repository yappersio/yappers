import { ModeArt } from "./ModeArt";
// Relay's phone kit: poster doors, terminal chrome, voice tiles and a split-door trip.
// Loaded lazily, only by the mobile runtime (shared/theme/mobileKit.ts).

import type { MobileKit, MobileSlotProps } from "../../../theme/mobileKit";
import { DockItem, HeaderArt, HomeHero, TabBed, VoiceStage } from "./slots";
import { spaceSwitch } from "./spaceSwitch";
import { RELAY_MOTION } from "../motionProfile";
import "./mobile.css";

function TabGlyph({ id }: MobileSlotProps["MobileTabGlyph"]) {
  return (
    <svg className="mobile-navigation-glyph" width="26" height="26" viewBox="0 0 26 26" fill="none"
      stroke="currentColor" strokeWidth="1.8" aria-hidden="true">
      {id === "home" ? <><path d="M5 23V5l4-3h13v18l-4 3H5Z" /><path d="M10 23V7h8v16M14 14h2" /></>
        : id === "messages" ? <><path d="M3 3h17l3 3v14H9l-6 4V3Z" /><path d="M7 8h12M7 12h12M7 16h6" /></>
        : id === "spaces" ? <><path d="M2 8h6v15H2V8ZM10 3h6v20h-6V3ZM18 6h6v17h-6V6Z" />
          <path d="M4 11h2M12 6h2M20 9h2M5 17h1M13 17h1M21 17h1" /></>
        : <><path d="M2 22V5l3-3h19M2 22h20l2-3V2M5 17h4l3-8 4 10 3-6h4" /><path d="M7 3v3M16 3v3M3 8h3" /></>}
    </svg>
  );
}

export const relayMobileKit: MobileKit = {
  slots: { MobileModeToggleArt: ModeArt, MobileTabGlyph: TabGlyph, MobileDockItem: DockItem, MobileHeaderArt: HeaderArt,
    MobileHomeHero: HomeHero, MobileVoiceStage: VoiceStage, MobileTabBed: TabBed },
  fonts: { "--hub-font-ui":'"Inter",system-ui,sans-serif', "--hub-font-display":'"Hub Bahnschrift","Inter",sans-serif' },
  motion: {
    push:[{transform:"translate3d(16%,0,0)",opacity:0},{transform:"translate3d(0,0,0)",opacity:1}],
    pop:[{transform:"translate3d(-6%,0,0)",opacity:.5},{transform:"translate3d(0,0,0)",opacity:1}],
    tab:[{transform:"translateY(6px)",opacity:0},{transform:"translateY(0)",opacity:1}],
    sheet:[{transform:"translateY(100%)"},{transform:"translateY(0)"}],
    durations:{route:220,tab:160,sheet:220},easing:"cubic-bezier(.16,1,.3,1)",spring:RELAY_MOTION.springs.standard,
  },spaceSwitch,haptics:{tab:"toggle",switch:"toggle"},
};
