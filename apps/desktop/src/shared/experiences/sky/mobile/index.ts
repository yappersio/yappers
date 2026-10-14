import { ModeArt } from "./ModeArt";
import type { MobileKit } from "../../../theme/mobileKit";
import { SKY_MOTION } from "../motionProfile";
import { Backdrop, DockItem, HeaderArt, HomeHero, ProfileBanner, TabMarker, VoiceStage } from "./slots";
import { spaceSwitch } from "./spaceSwitch";
import "./mobile.css";

/** Open Sky: place windows, paper sheets and an outdoor voice stage. */
export const skyMobileKit: MobileKit = {
  backdrop: "stage",
  slots: { MobileModeToggleArt: ModeArt, MobileHeaderArt: HeaderArt, MobileDockItem: DockItem, MobileBackdrop: Backdrop,
    MobileHomeHero: HomeHero, MobileTabMarker: TabMarker, MobileVoiceStage: VoiceStage,
    MobileProfileBanner: ProfileBanner },
  fonts: {
    "--hub-font-display": '"Monda", "Inter", system-ui, sans-serif',
    "--hub-font-ui": '"Inter", system-ui, sans-serif',
    "--hub-font-label": '"Hub Bahnschrift", "Inter", system-ui, sans-serif',
    "--hub-font-mono": '"Fira Code", monospace',
  },
  motion: {
    push: [{ transform: "translate3d(16%,0,0)", opacity: 0 }, { transform: "translate3d(0,0,0)", opacity: 1 }],
    pop: [{ transform: "translate3d(-5%,0,0)", opacity: .6 }, { transform: "translate3d(0,0,0)", opacity: 1 }],
    tab: [{ transform: "translateY(8px)", opacity: .5 }, { transform: "translateY(0)", opacity: 1 }],
    sheet: [{ transform: "translateY(100%)", opacity: .7 }, { transform: "translateY(0)", opacity: 1 }],
    durations: { route: 260, tab: 180, sheet: 280 }, easing: "cubic-bezier(.16,1,.3,1)",
    spring: SKY_MOTION.springs.gentle,
  }, spaceSwitch, haptics: { switch: "toggle" },
};
