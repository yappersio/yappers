// Pixel City's welcome card: a pixel scene behind the sprite and greeting,
// with a readability scrim and the look's whole-pixel frame.

import type { HomeHeroProps } from "../../../theme/decorSlots";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";
import { PlaceScene } from "./PlaceScene";

/** About this many cells across the hero (4 px cells at 1440 px). */
const HERO_COLUMNS = 288;

export function HomeHero({ place, profile, children }: HomeHeroProps) {
  return (
    <section data-scope="home-hero" data-part="root"
      className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-root"
    >
      <PlaceScene place={place} columns={HERO_COLUMNS} scope="home-hero" part="art" />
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
