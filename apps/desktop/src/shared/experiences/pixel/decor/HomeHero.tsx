// Pixel City's Home hero (design-system 4.5.1 "HomeHero"): a 200 px pixel
// scene of the Home place across the page (whole device pixels per cell),
// and your sprite, name and the greeting on a framed plate over it, never
// set on the art itself.

import type { HomeHeroProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";
import { PlaceScene } from "./PlaceScene";

/** About this many cells across the hero (4 px cells at 1440 px). */
const HERO_COLUMNS = 288;

export function HomeHero({ place, profile, children }: HomeHeroProps) {
  return (
    <section data-scope="home-hero" data-part="root">
      <PlaceScene place={place} columns={HERO_COLUMNS} scope="home-hero" part="art" />
      <div data-scope="home-hero" data-part="content">
        {profile !== null && (
          <>
            <HubAvatar seed={profile.accountId} name={profile.displayName ?? ""} size="xl" />
            {profile.displayName !== null && (
              <p data-scope="home-hero" data-part="name" data-type="page-title" lang={userTextLang(profile.displayName)}>
                {profile.displayName}
              </p>
            )}
          </>
        )}
        {children}
      </div>
    </section>
  );
}
