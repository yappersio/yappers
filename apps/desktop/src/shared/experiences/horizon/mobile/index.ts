import { ModeArt } from "./ModeArt";
// Horizon's phone kit (mobile overhaul, the Horizon pilot): the limb under the app bar with its
// glint, the globe rising under the tabs with the current tab's beacon on its crown, the Spaces as
// beacons in the dock, the Home place's world behind Home and the Spaces list, the coordinates
// hero, the voice floor, the rising motion and the beacon-rise Space switch. Loaded lazily, only
// by the mobile runtime (shared/theme/mobileKit.ts); its stylesheet comes with it.

import type { MobileKit } from "../../../theme/mobileKit";
import { HORIZON_MOTION } from "../motionProfile";
import { DockItem, HeaderArt, TabBed, TabMarker } from "./arc";
import { spaceSwitch } from "./spaceSwitch";
import { HomeHero, VoiceStage } from "./stage";
import { Backdrop } from "./world";
import "./mobile.css";

/** The mockup's lift spring as a curve: fast out, a long soft settle. */
const LIFT = "cubic-bezier(.22,1,.36,1)";

export const horizonMobileKit: MobileKit = {
  slots: { MobileModeToggleArt: ModeArt,
    MobileHeaderArt: HeaderArt,
    MobileTabBed: TabBed,
    MobileTabMarker: TabMarker,
    MobileDockItem: DockItem,
    MobileBackdrop: Backdrop,
    MobileHomeHero: HomeHero,
    MobileVoiceStage: VoiceStage,
  },
  motion: {
    // A page rises in from the right over a dimming stage; pop slides the stage back.
    push: [
      { transform: "translate3d(42%,0,0) scale(.985)", opacity: 0 },
      { transform: "translate3d(0,0,0) scale(1)", opacity: 1 },
    ],
    pop: [
      { transform: "translate3d(-16%,0,0)", opacity: 0.7 },
      { transform: "translate3d(0,0,0)", opacity: 1 },
    ],
    // A tab rises from the horizon.
    tab: [
      { transform: "translate3d(0,14px,0)", opacity: 0 },
      { transform: "translate3d(0,0,0)", opacity: 1 },
    ],
    sheet: [
      { transform: "translate3d(0,100%,0) scale(.98)", opacity: 0.6 },
      { transform: "translate3d(0,0,0) scale(1)", opacity: 1 },
    ],
    durations: { route: 320, tab: 240, sheet: 300 },
    easing: LIFT,
    spring: HORIZON_MOTION.springs.gentle,
  },
  spaceSwitch,
  haptics: { switch: "toggle" },
};
