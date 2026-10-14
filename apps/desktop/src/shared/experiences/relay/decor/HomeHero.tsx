// Relay's welcome card: the Home poster behind the identicon and condensed greeting,
// with static scanlines and a readability scrim across the same surface.

import type { HomeHeroProps } from "../../../theme/decorSlots";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";
import { PlaceCanvas } from "./SpaceHeader";

export function HomeHero({ place, profile, children }: HomeHeroProps) {
  return (
    <section data-scope="home-hero" data-part="root"
      className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-root"
    >
      <div data-scope="home-hero" data-part="art" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-art"
      >
        <PlaceCanvas place={place} part="art-canvas" />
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
