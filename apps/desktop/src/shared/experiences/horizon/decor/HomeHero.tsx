// Horizon's Home hero (design-system 4.4.1 "HomeHero"): a 220 px band of
// your Home place's environment across the stage (radius 26), cropped around
// its horizon, with the limb line and the glint (ambient `decor`), and the
// greeting over the readability gradient at its foot: your avatar, your name
// and, here and only here, an artwork's own name and coordinates in Fira
// caps ("ISTANBUL" and "41.01 N 28.98 E"), because on Home the place is the
// artwork itself. The band is drawn from the place's baked world, once per
// settled size.

import { useEffect, useRef, useState } from "react";

import { useI18n } from "../../../../i18n/I18nProvider";
import type { HomeHeroProps } from "../../../theme/decorSlots";
import { catalogImage } from "../../../ui/art/catalogModel";
import { catalogLabel } from "../../../ui/art/catalogChoices";
import { derivePlace } from "../../../ui/art/placeModel";
import { textures } from "../../../ui/portal/textureCache";
import { HubAvatar } from "../../../ui/primitive/HubAvatar";
import { APEX_Y, WORLD_BLEED } from "../geometry";
import { Glint, Limb } from "./Limb";
import { useHorizonWorld } from "./useWorld";

/** The band's height and where its horizon sits in it. */
const BAND_H = 220;
const BAND_HORIZON = 132;

export function HomeHero({ place, profile, children }: HomeHeroProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.experienceHorizon.home;
  const canvas = useRef<HTMLCanvasElement>(null);
  const world = useHorizonWorld(place);
  const [width, setWidth] = useState(0);
  useEffect(() => {
    const element = canvas.current;
    if (element === null) return undefined;
    const observer = new ResizeObserver(([entry]) => {
      const size = entry?.contentBoxSize[0];
      if (size !== undefined) setWidth(Math.round(size.inlineSize));
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  useEffect(() => {
    const element = canvas.current;
    const bitmap = world.key === null ? null : textures.get(world.key);
    if (element === null || bitmap === null || width === 0) return;
    const scale = bitmap.width / world.width;
    element.width = Math.round(width * world.dpr);
    element.height = Math.round(BAND_H * world.dpr);
    const ctx = element.getContext("2d");
    if (ctx === null) return;
    const sx = (world.width / 2 - width / 2) * scale;
    const sy = (APEX_Y - BAND_HORIZON + WORLD_BLEED.top) * scale;
    ctx.drawImage(bitmap, sx, sy, width * scale, BAND_H * scale, 0, 0, element.width, element.height);
  }, [width, world.dpr, world.key, world.width]);
  const catalog=derivePlace(place).catalog;
  const image=catalog===null?null:catalogImage(catalog.id,"horizon-dark");
  const coordinates=catalog?.coordinates??null;
  const format = new Intl.NumberFormat(localeTag, { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  return (
    <section data-scope="home-hero" data-part="root"
      className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-root"
    >
      <div data-scope="home-hero" data-part="art" data-decor="" aria-hidden="true"
        className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-art"
      >
        <canvas ref={canvas} data-scope="home-hero" data-part="world"
          className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-world"
        />
        <div data-scope="home-hero" data-part="horizon"
          className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-horizon"
        >
          <Limb width={width} shade={false} />
          {width > 0 && <Glint key={width} width={width} layer="decor" />}
        </div>
        <div data-scope="home-hero" data-part="shade"
          className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-shade"
        />
      </div>
      <div data-scope="home-hero" data-part="content"
        className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-content"
      >
        {image !== null && (
          <p data-scope="home-hero" data-part="place" data-numeric=""
            className="hub-has-scope hub-scope-home-hero hub-has-part hub-part-place"
          >
            <span>{catalogLabel(image,messages.backdrops)}</span>
            {coordinates!==null&&<><span aria-hidden="true">{" \u00b7 "}</span><span>{text.coordinates(format.format(coordinates.latitude),format.format(coordinates.longitude))}</span></>}
          </p>
        )}
        {profile !== null && (
          <HubAvatar seed={profile.accountId} name={profile.displayName ?? ""} size="xl" />
        )}
        {children}
      </div>
    </section>
  );
}
