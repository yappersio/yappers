// Horizon's arc on the phone (design-system 4.4 "Horizon arc"): the globe's limb under the app
// bar, with the glint running along it, and the globe rising at the screen's foot as the tab
// bar's bed, the current tab's beacon standing on its crown. A phone is too narrow for the
// desktop's 3200 px globe to read as a curve, so the phone's arcs bow by a fixed sag instead.
// The drawings stretch with their box (`preserveAspectRatio="none"`, strokes not scaled), so
// nothing measures layout. Two ambient loops at most: the glint and the crown beacon's breath.

import { useRef } from "react";

import { useSpaceIconUrl } from "../../../../features/scopedSpaces/spaceImages";
import type { MobileSlotProps } from "../../../theme/mobileKit";
import { useMobileAmbientLoop } from "../../../ui/motion/mobileAmbient";
import { useLens } from "../decor/useLens";

/** The app bar's limb: a 100 x 20 box, the apex 6 high, the edges at the foot. */
const HEADER_LIMB = "M -4 20 Q 50 2 104 20";
/** The tab bar's globe: a 100 x 24 box, the crown 2 from the top, the edges 18 down. */
const DOCK_LIMB = "M -2 18 Q 50 -14 102 18";
const DOCK_EARTH = `${DOCK_LIMB} L 102 24 L -2 24 Z`;

/** The glint's period (ms): a sweep over the first half, then a rest. */
const GLINT_MS = 9_000;

export function HeaderArt(_props: MobileSlotProps["MobileHeaderArt"]) {
  const glint = useRef<HTMLDivElement>(null);
  // The glint turns about the limb's centre far below (its CSS transform-origin), so it runs along
  // the arc on the compositor, as the desktop's does about the globe's pivot.
  useMobileAmbientLoop("decor", glint, (element) => [
    element.animate(
      [
        { transform: "rotate(-7deg)", opacity: 0 },
        { transform: "rotate(-4deg)", opacity: 1, offset: 0.12 },
        { transform: "rotate(4deg)", opacity: 1, offset: 0.33 },
        { transform: "rotate(7deg)", opacity: 0, offset: 0.45 },
        { transform: "rotate(7deg)", opacity: 0 },
      ],
      { duration: GLINT_MS, delay: 1_200, iterations: Infinity, easing: "linear" },
    ),
  ]);
  return (
    <div data-scope="horizon-mobile" data-part="header-art" className="mobile-horizon-header">
      <div className="mobile-horizon-header-sun" />
      <svg className="mobile-horizon-header-limb" viewBox="0 0 100 20" preserveAspectRatio="none" focusable="false">
        <path className="mobile-horizon-earth" d={`${HEADER_LIMB} L 104 24 L -4 24 Z`} />
        <path className="mobile-horizon-air" d={HEADER_LIMB} vectorEffect="non-scaling-stroke" />
        <path className="mobile-horizon-line" d={HEADER_LIMB} vectorEffect="non-scaling-stroke" />
      </svg>
      <div ref={glint} className="mobile-horizon-glint" />
    </div>
  );
}

/** The globe rising at the foot: its shade, its air and the sunlit line. */
export function TabBed(_props: MobileSlotProps["MobileTabBed"]) {
  return (
    <span data-scope="horizon-mobile" data-part="dock-bed" className="mobile-horizon-dock-bed">
      <svg className="mobile-horizon-dock-limb" viewBox="0 0 100 24" preserveAspectRatio="none" focusable="false">
        <path className="mobile-horizon-dock-earth" d={DOCK_EARTH} />
        <path className="mobile-horizon-air" d={DOCK_LIMB} vectorEffect="non-scaling-stroke" />
        <path className="mobile-horizon-line" d={DOCK_LIMB} vectorEffect="non-scaling-stroke" />
      </svg>
      <span className="mobile-horizon-dock-ground" />
    </span>
  );
}

/** The current tab's beacon: a halo and the sun, breathing slowly. */
export function TabMarker(_props: MobileSlotProps["MobileTabMarker"]) {
  const halo = useRef<HTMLSpanElement>(null);
  useMobileAmbientLoop("beacon", halo, (element) => [
    element.animate([{ opacity: 0.55, transform: "scale(.92)" }, { opacity: 1, transform: "scale(1)" }], {
      duration: 2_400, direction: "alternate", iterations: Infinity, easing: "ease-in-out",
    }),
  ]);
  return (
    <span data-scope="horizon-mobile" data-part="beacon" className="mobile-horizon-beacon">
      <span ref={halo} className="mobile-horizon-beacon-halo" />
      <span className="mobile-horizon-beacon-sun" />
    </span>
  );
}

/** A Space as a beacon: its picture in a glossed lens; the current one ringed by its orbit. */
export function DockItem({ item, current }: MobileSlotProps["MobileDockItem"]) {
  const icon = useSpaceIconUrl(item.spaceId);
  const lens = useLens(item.place);
  const picture = icon ?? lens;
  return (
    <span data-scope="horizon-mobile" data-part="dock-beacon" data-current={current ? "" : undefined}
      className="mobile-horizon-lens-beacon" aria-hidden="true">
      {current && (
        <svg className="mobile-horizon-orbit" viewBox="0 0 100 100" focusable="false">
          <circle className="mobile-horizon-orbit-ring" cx="50" cy="50" r="47" />
          <circle className="mobile-horizon-orbit-sun" cx="50" cy="3" r="4" />
        </svg>
      )}
      <span className="mobile-horizon-lens">
        {picture === null ? <span className="mobile-horizon-lens-code" data-user-text="">{item.code}</span>
          : <img src={picture} alt="" draggable={false} />}
      </span>
    </span>
  );
}
