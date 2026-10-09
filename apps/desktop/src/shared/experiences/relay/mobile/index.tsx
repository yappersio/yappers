// Relay's phone kit: the door dock and the stroke tab glyphs. Loaded lazily, only by the mobile
// runtime (shared/theme/mobileKit.ts).

import type { MobileKit, MobileSlotProps } from "../../../theme/mobileKit";
import { DoorArt } from "../decor/SpaceSwitcher";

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

function DockItem({ item }: MobileSlotProps["MobileDockItem"]) {
  return (
    <span className="mobile-space-art mobile-space-art-relay" aria-hidden="true">
      <DoorArt item={item} still />
    </span>
  );
}

export const relayMobileKit: MobileKit = {
  slots: { MobileTabGlyph: TabGlyph, MobileDockItem: DockItem },
};
