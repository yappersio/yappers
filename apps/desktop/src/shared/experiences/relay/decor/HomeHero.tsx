// Relay's Home hero (design-system 4.6.1 "HomeHero"): a 220 px poster panel
// of the Home place in full colour with static scanlines and the node chip
// "NODE // HOME"; your identicon, name and the greeting sit beside the
// panel as condensed caps, never over art.

import { useI18n } from "../../../../i18n/I18nProvider";
import type { HomeHeroProps } from "../../../theme/decorSlots";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";
import { PlaceCanvas } from "./SpaceHeader";

export function HomeHero({ place, profile, children }: HomeHeroProps) {
  const { messages } = useI18n();
  const text = messages.experienceRelay.home;
  return (
    <section data-scope="home-hero" data-part="root"
      className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-root"
    >
      <div data-scope="home-hero" data-part="art" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-art"
      >
        <PlaceCanvas place={place} part="art-canvas" />
        <span data-scope="home-hero" data-part="node"
          className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-node"
        >
          {text.node} <i>{"//"}</i> <b>{text.home}</b>
        </span>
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
