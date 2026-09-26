// Default Home hero (design-system 2.7, 10.10): your place as a quiet
// surface, with your avatar and name over it. A pack draws the place itself
// (4.x.1); the readability gradient is part of its art.

import type { HomeHeroProps } from "../../../shared/theme/decorSlots";
import { userTextLang } from "../../../shared/theme/userTextLang";
import { HubAvatar } from "../../../shared/ui/primitive/HubAvatar";

export function HomeHero({ profile, children }: HomeHeroProps) {
  return (
    <section data-scope="home-hero" data-part="root">
      <div data-scope="home-hero" data-part="art" data-decor="" aria-hidden="true" />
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
