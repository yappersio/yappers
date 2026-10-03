// Aperture's Home hero (design-system 4.3.1 "HomeHero"): a wide pill
// aperture (the full width, 200 px tall, radius 100) onto your Home place,
// framed as the portal frames a place and drifting over 44 s (ambient);
// your lens, name and the greeting sit beside it on the sheet, never over
// art.

import type { HomeHeroProps } from "../../../theme/decorSlots";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";
import { placeFramings } from "../art/renderPlace";
import { REF } from "../portal/curves";
import { FittedAperture } from "./aperture";

export function HomeHero({ place, profile, children }: HomeHeroProps) {
  const framings = placeFramings(place);
  return (
    <section data-scope="home-hero" data-part="root"
      className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-root"
    >
      <div data-scope="home-hero" data-part="art" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-art"
      >
        <FittedAperture
          place={place}
          drift
          framing={(w) => ({ width: (framings.portal.W * w) / REF.w, f: framings.portal.f })}
        />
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
