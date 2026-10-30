import { useEffect, useState } from "react";
import { HomeHero as SharedHomeHero } from "../../../../app/shell/decor-defaults/HomeHero";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import { catalogSource } from "../../../ui/art/catalogImages";
import { LOOK_DEFAULT_IMAGE } from "../../../ui/art/catalogModel";

const fullUrls = new Map<string, string>();
type Picture = { id: string; url: string; arrival?: true };
export function HomeHero(props: DecorSlotProps["HomeHero"]) {
  const id = props.place.id;
  const [image, setImage] = useState<Picture | null>(() =>
    fullUrls.has(id) ? { id, url: fullUrls.get(id)! } : null);
  useEffect(() => {
    let active = true;
    if (id !== LOOK_DEFAULT_IMAGE["terminal-dark"] && !fullUrls.has(id))
      void catalogSource(id).then(async url => {
        const picture = new Image(); picture.src = url;
        await picture.decode();
        fullUrls.set(id, url);
        if (active) setImage({ id, url, arrival: true });
      }).catch(() => undefined);
    return () => { active = false; };
  }, [id]);
  const source = image?.id === id ? image.url : fullUrls.get(id);
  return <SharedHomeHero {...props} art={source &&
    <img className="terminal-home-picture" src={source} alt="" draggable={false}
      data-arrival={image?.id === id && image.arrival ? "" : undefined} />} />;
}
