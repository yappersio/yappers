import { useStore } from "zustand";
import { HomeHero as SharedHomeHero } from "../../../../app/shell/decor-defaults/HomeHero";
import { HOME_PLACE_KEY, spaceArtStore } from "../../../../state/appearance/spaceArtStore";
import type { HomeHeroProps } from "../../../theme/decorSlots";
import { catalogThumbnail } from "../../../ui/art/catalogImages";
import { LOOK_DEFAULT_IMAGE } from "../../../ui/art/catalogModel";

export function HomeHero(props: HomeHeroProps) {
  const chosen = useStore(spaceArtStore, state => state.entries[HOME_PLACE_KEY]);
  const image = chosen && chosen.id !== LOOK_DEFAULT_IMAGE["terminal-dark"]
    ? catalogThumbnail(chosen.id) : null;
  return <SharedHomeHero {...props} art={image &&
    <img className="terminal-home-picture" src={image} alt="" draggable={false} />} />;
}
