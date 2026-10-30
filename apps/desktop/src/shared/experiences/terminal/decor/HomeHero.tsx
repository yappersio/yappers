import { useEffect, useState } from "react";
import { HomeHero as SharedHomeHero } from "../../../../app/shell/decor-defaults/HomeHero";
import type { HomeHeroProps } from "../../../theme/decorSlots";
import { catalogSource, catalogThumbnail } from "../../../ui/art/catalogImages";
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
  const source = image?.id === id ? image.url : catalogThumbnail(id);
  return <SharedHomeHero {...props} art={id !== LOOK_DEFAULT_IMAGE["terminal-dark"] &&
    <img className="terminal-home-picture" src={source} alt="" draggable={false} />} />;
}
