import { ModeArt } from "./ModeArt";
// Night Transit's phone kit: its condensed sign face. On Windows the skin's stacks start with the
// local Bahnschrift faces; a phone has none, so the bundled Hub Bahnschrift (Saira, with its width
// axis for the roles' 75 % stretch) comes first. Loaded lazily, only by the mobile runtime.

import type { MobileKit } from "../../../theme/mobileKit";
import { Backdrop, DockItem, HeaderArt, HomeHero, TabBed, TabMarker, VoiceStage } from "./slots";
import { spaceSwitch } from "./spaceSwitch";
import { NIGHT_MOTION } from "../motionProfile";
import "./mobile.css";

const SIGN = '"Hub Bahnschrift", "Inter", system-ui, sans-serif';

export const nightMobileKit: MobileKit = {
  backdrop:"stage",
  slots:{MobileHeaderArt:HeaderArt,MobileDockItem:DockItem,MobileHomeHero:HomeHero,MobileBackdrop:Backdrop,
    MobileTabBed:TabBed,MobileTabMarker:TabMarker,MobileVoiceStage:VoiceStage},
  fonts: {
    "--night-font-display": SIGN,
    "--night-font-sign": SIGN,
    "--hub-font-display":SIGN,
    "--hub-font-ui":'"Inter",system-ui,sans-serif',
  },
  motion:{
    push:[{transform:"translate3d(24%,0,0)",opacity:0},{transform:"translate3d(0,0,0)",opacity:1}],
    pop:[{transform:"translate3d(-8%,0,0)",opacity:.7},{transform:"translate3d(0,0,0)",opacity:1}],
    tab:[{transform:"translateY(8px)",opacity:.3},{transform:"translateY(0)",opacity:1}],
    sheet:[{transform:"translateY(100%)",opacity:.8},{transform:"translateY(0)",opacity:1}],
    durations:{route:280,tab:180,sheet:260},easing:"cubic-bezier(.16,1,.3,1)",spring:NIGHT_MOTION.springs.gentle,
  },spaceSwitch,haptics:{switch:"toggle"},
};
