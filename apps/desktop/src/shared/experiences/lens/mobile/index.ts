import { ModeArt } from "./ModeArt";
import type { MobileKit } from "../../../theme/mobileKit";
import { LENS_MOTION } from "../motionProfile";
import { Backdrop, DockItem, HeaderArt, HomeHero, TabBed, TabMarker, VoiceStage } from "./slots";
import { spaceSwitch } from "./spaceSwitch";
import "./mobile.css";

/** Aperture on a phone: a frame around one sheet, metal lenses, an iris and a quiet reading rhythm. */
export const lensMobileKit: MobileKit = {
  backdrop: "stage",
  slots: { MobileModeToggleArt: ModeArt, MobileHeaderArt: HeaderArt, MobileDockItem: DockItem, MobileHomeHero: HomeHero,
    MobileTabMarker: TabMarker, MobileTabBed: TabBed, MobileBackdrop: Backdrop, MobileVoiceStage: VoiceStage },
  fonts: { "--hub-font-ui": '"Inter", system-ui, sans-serif',
    "--hub-font-display": '"Inter", system-ui, sans-serif' },
  motion: {
    push: [{ transform: "translate3d(22%,0,0) scale(.99)", opacity: 0 }, { transform: "translate3d(0,0,0) scale(1)", opacity: 1 }],
    pop: [{ transform: "translate3d(-8%,0,0)", opacity: .7 }, { transform: "translate3d(0,0,0)", opacity: 1 }],
    tab: [{ transform: "scale(1.012)", opacity: .3 }, { transform: "scale(1)", opacity: 1 }],
    sheet: [{ transform: "translate3d(0,100%,0)", opacity: .8 }, { transform: "translate3d(0,0,0)", opacity: 1 }],
    durations: { route: 280, tab: 180, sheet: 240 }, easing: "cubic-bezier(.22,.8,.24,1)",
    spring: LENS_MOTION.springs.standard,
  },
  spaceSwitch, haptics: { switch: "toggle" },
};
