// Night Transit Home hero (design-system 4.2.1 HomeHero): a station banner of
// your Home place graded to blue hour, 220 px high, its lit windows
// twinkling (stepped, ambient decor), with a platform-sign strip along its
// bottom holding your avatar, your name and what the route adds, over the
// readability gradient.

import { useMemo, useRef } from "react";

import type { HomeHeroProps } from "../../../theme/decorSlots";
import { placeKey } from "../../../ui/art/placeModel";
import { between, subRandom } from "../../../ui/art/seed";
import { useAmbientLoop } from "../../../ui/motion/ambientPolicy";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";
import { twinkleAnimations } from "../portal/layers";
import { NightPlace } from "./WorldBackdrop";

/** How many windows twinkle over the banner's city (above the sign strip). */
const WINDOWS = 14;

export function HomeHero({ place, profile, children }: HomeHeroProps) {
  const windows = useRef<HTMLDivElement>(null);
  const key = placeKey(place);
  const spots = useMemo(() => {
    const random = subRandom(key, "night-twinkle");
    return Array.from({ length: WINDOWS }, () => ({ left: between(random, 6, 94), top: between(random, 34, 62) }));
  }, [key]);
  useAmbientLoop("decor", windows, (element) =>
    twinkleAnimations([...element.querySelectorAll('[data-scope="home-hero"][data-part="window"]')]),
  );
  return (
    <section data-scope="home-hero" data-part="root"
      className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-root"
    >
      <div data-scope="home-hero" data-part="art" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-art"
      >
        <NightPlace place={place} use="banner" live />
        <div ref={windows} data-scope="home-hero" data-part="windows"
          className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-windows"
        >
          {spots.map((spot, index) => (
            <i
              key={index}
              data-scope="home-hero"
              data-part="window"
              style={{ left: `${spot.left.toFixed(2)}%`, top: `${spot.top.toFixed(2)}%` }}
              className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-window"
            />
          ))}
        </div>
      </div>
      <div data-scope="home-hero" data-part="content"
        className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-content"
      >
        {profile !== null && (
          <HubAvatar seed={profile.accountId} name={profile.displayName ?? ""} size="xl" />
        )}
        {children}
      </div>
    </section>
  );
}
