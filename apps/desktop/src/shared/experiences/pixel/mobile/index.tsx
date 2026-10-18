// Pixel City's phone kit: the landmark dock with its icon sign, the pixel tab glyphs and the
// whole-pixel profile banner. Loaded lazily, only by the mobile runtime (shared/theme/mobileKit.ts).

import type { MobileKit, MobileSlotProps } from "../../../theme/mobileKit";
import { useSpaceIconUrl } from "../../../../features/scopedSpaces/spaceImages";
import { PlaceScene } from "../decor/PlaceScene";
import { SpaceLandmark } from "../decor/SpaceSwitcher";
import { PIXEL_MOTION } from "../motionProfile";
import { HeaderArt, HomeHero, TabBed, VoiceStage } from "./slots";
import { spaceSwitch } from "./spaceSwitch";
import "./mobile.css";

const GLYPHS = {
  people: "M5 3h5v5H5z M3 10h9v10H3z M15 5h4v4h-4z M14 11h7v9h-7z",
  messages: "M2 4h18v14H10v2H8v2H4v-4H2z M6 8v2h10V8z M6 12v2h6v-2z",
  settings: "M10 1h4v3h-4z M10 20h4v3h-4z M1 10h3v4H1z M20 10h3v4h-3z M3 3h3v3H3z M18 3h3v3h-3z M3 18h3v3H3z M18 18h3v3h-3z M6 5h12v14H6z M10 10v4h4v-4z",
  spaces: "M2 10h6v12H2z M10 2h6v20h-6z M18 8h4v14h-4z M4 12h2v2H4z M4 16h2v2H4z M12 4h2v2h-2z M12 8h2v2h-2z M12 12h2v2h-2z M12 18h2v4h-2z M20 10h1v2h-1z M20 14h1v2h-1z",
} as const;

function TabGlyph({ id }: MobileSlotProps["MobileTabGlyph"]) {
  return (
    <svg className="mobile-navigation-glyph" width="24" height="24" viewBox="0 0 24 24" fill="currentColor"
      fillRule="evenodd" shapeRendering="crispEdges" aria-hidden="true">
      <path d={GLYPHS[id]} />
    </svg>
  );
}

function DockItem({ item }: MobileSlotProps["MobileDockItem"]) {
  const image = useSpaceIconUrl(item.spaceId);
  return (
    <span className="mobile-space-art mobile-space-art-pixel" aria-hidden="true">
      <SpaceLandmark item={item} still />
      {image && <img className="mobile-space-icon-sign" src={image} alt="" draggable={false} />}
    </span>
  );
}

function ProfileBanner({ place }: MobileSlotProps["MobileProfileBanner"]) {
  return <PlaceScene place={place} columns={144} scope="profile-banner" part="root" />;
}

export const pixelMobileKit: MobileKit = {
  slots: { MobileTabGlyph: TabGlyph, MobileDockItem: DockItem, MobileProfileBanner: ProfileBanner,
    MobileHeaderArt: HeaderArt, MobileTabBed: TabBed, MobileHomeHero: HomeHero, MobileVoiceStage: VoiceStage },
  fonts: { "--hub-font-ui": '"Inter", system-ui, sans-serif' },
  motion: {
    push: [{ transform: "translate3d(24px,0,0)", opacity: 0 }, { transform: "translate3d(0,0,0)", opacity: 1 }],
    pop: [{ transform: "translate3d(-12px,0,0)", opacity: .5 }, { transform: "translate3d(0,0,0)", opacity: 1 }],
    tab: [{ transform: "translate3d(0,8px,0)", opacity: .5 }, { transform: "translate3d(0,0,0)", opacity: 1 }],
    sheet: [{ transform: "translate3d(0,100%,0)" }, { transform: "translate3d(0,0,0)" }],
    durations: { route: 200, tab: 160, sheet: 240 }, easing: "steps(4, jump-end)",
    spring: PIXEL_MOTION.springs.standard,
  },
  spaceSwitch, haptics: { tab: "toggle", switch: "toggle" },
};
