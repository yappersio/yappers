// Aperture's Home hero (design-system 4.3.1 "HomeHero"): your lens, name and the greeting on the
// sheet. The pill aperture onto your Home place that once topped it is gone (decision, 2026-10-05):
// the backdrop behind the panels already shows the place.

import type { HomeHeroProps } from "../../../theme/decorSlots";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";

export function HomeHero({ profile, children }: HomeHeroProps) {
  return (
    <section data-scope="home-hero" data-part="root"
      className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-root"
    >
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
