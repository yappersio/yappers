import { useEffect, useState } from "react";
import { HomeHero as SharedHomeHero } from "../../../../app/shell/decor-defaults/HomeHero";
import type { HomeHeroProps } from "../../../theme/decorSlots";
import { catalogSource } from "../../../ui/art/catalogImages";
import { LOOK_DEFAULT_IMAGE } from "../../../ui/art/catalogModel";

export function HomeHero(props: HomeHeroProps) {
  const [image, setImage] = useState<{ id: string; url: string } | null>(null);
  const id = props.place.id;
  useEffect(() => {
    let active = true;
    if (id !== LOOK_DEFAULT_IMAGE["terminal-dark"])
      void catalogSource(id).then(url => { if (active) setImage({ id, url }); });
    return () => { active = false; };
  }, [id]);
  return <SharedHomeHero {...props} art={image?.id === id &&
    <img className="terminal-home-picture" src={image.url} alt="" draggable={false} />} />;
}
