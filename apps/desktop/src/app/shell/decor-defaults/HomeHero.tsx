// Default Home hero (design-system 2.7, 10.10): your place as a quiet
// surface, with your avatar and name over it. A pack draws the place itself
// (4.x.1); the readability gradient is part of its art.

import type { ReactNode } from "react";
import type { HomeHeroProps } from "../../../shared/theme/decorSlots";
import { HubAvatar } from "../../../shared/ui/primitive/HubAvatar";

export function HomeHero({ profile, children, art }: HomeHeroProps & { art?: ReactNode }) {
  return (
    <section data-scope="home-hero" data-part="root"
      className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-root"
    >
      <div data-scope="home-hero" data-part="art" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-art"
      >{art}</div>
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
