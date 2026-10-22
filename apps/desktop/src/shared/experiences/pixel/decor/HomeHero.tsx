// Pixel City's welcome card: the place's artwork behind the sprite and greeting,
// with a readability scrim and the look's whole-pixel frame.

import type { HomeHeroProps } from "../../../theme/decorSlots";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";
import { PlaceScene } from "./PlaceScene";

export function HomeHero({ place, profile, children }: HomeHeroProps) {
  return (
    <section data-scope="home-hero" data-part="root"
      className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-root"
    >
      <PlaceScene place={place} scope="home-hero" part="art" />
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
