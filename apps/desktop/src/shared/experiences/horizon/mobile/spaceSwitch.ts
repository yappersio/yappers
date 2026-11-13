// Horizon's Space switch on the phone (0.0.1 test #124 and m39): a calm fade, as on the desktop --
// the destination's pre-baked world (or the look's sky gradient without one) fades in under the
// Space's name, the route changes at `coverAt`, then the cover fades onto the destination's stage.
// No art slides and no circle opens: transform and opacity only, on ordinary layers, so a phone
// does not pay for a large clip or a re-rasterised world every frame.
//
// Only a world already baked is shown: baking one now would cost the frames the switch needs.

import type { MobileSpaceSwitch, MobileSpaceSwitchContext } from "../../../theme/mobileKit";
import { catalogThumbnail } from "../../../ui/art/catalogImages";
import { textures } from "../../../ui/portal/textureCache";
import { currentWorldTarget } from "../../../ui/portal/worldBakeQueue";
import { WORLD_BLEED } from "../geometry";
import { horizonKey, paintWorld } from "../world";

const DURATION = 480;
const COVER_AT = 220;
const EASE = "cubic-bezier(.2,.8,.2,1)";

function part(doc: Document, className: string): HTMLDivElement {
  const element = doc.createElement("div");
  element.className = className;
  return element;
}

export function spaceSwitch({ layer, to, arrived }: MobileSpaceSwitchContext): MobileSpaceSwitch {
  const doc = layer.ownerDocument;
  const view = doc.defaultView!;
  const width = view.innerWidth;
  const height = view.innerHeight;
  layer.classList.add("mobile-horizon-switch");

  const target = currentWorldTarget();
  const key = horizonKey("horizon-world", to.place, target);
  const world = doc.createElement("canvas");
  world.className = "mobile-horizon-switch-world";
  Object.assign(world.style, {
    top: `${-WORLD_BLEED.top}px`,
    width: `${target.width}px`,
    height: `${target.height + WORLD_BLEED.top + WORLD_BLEED.bottom}px`,
    willChange: "opacity",
  });
  if (textures.has(key)) void paintWorld(world, key, textures);
  const sky = part(doc, "mobile-horizon-switch-sky");
  const art = doc.createElement("img");
  art.className = "mobile-horizon-switch-art";
  art.src = catalogThumbnail(to.place.id);
  art.alt = "";
  const title = part(doc, "mobile-horizon-switch-title");
  title.textContent = to.label;
  title.dataset.userText = "";
  title.style.top = `${Math.round(height * 0.42)}px`;
  title.style.willChange = "transform, opacity";
  sky.style.willChange = "opacity";
  layer.append(sky, art, world, title);

  const at = (from: number, until: number) => ({
    delay: from,
    duration: until - from,
    easing: EASE,
    fill: "both" as const,
  });
  const cover = [
    sky.animate([{ opacity: 0 }, { opacity: 1 }], at(0, 220)),
    art.animate([{ opacity: 0 }, { opacity: 1 }], at(0, 240)),
    world.animate([{ opacity: 0 }, { opacity: 1 }], at(40, 340)),
    title.animate(
      [{ opacity: 0, transform: "translate3d(-50%, 8px, 0)" },
        { opacity: 1, transform: "translate3d(-50%, 0, 0)" }],
      at(120, 300),
    ),
  ];
  const settled = Promise.all([arrived, ...cover.map((animation) => animation.finished)]);
  const done = settled.then(() => {
    const out = { duration: DURATION - 300, easing: EASE, fill: "forwards" as const };
    return Promise.all([
      sky.animate([{ opacity: 1 }, { opacity: 0 }], out).finished,
      art.animate([{ opacity: 1 }, { opacity: 0 }], out).finished,
      world.animate([{ opacity: 1 }, { opacity: 0 }], out).finished,
      title.animate(
        [{ opacity: 1, transform: "translate3d(-50%, 0, 0)" },
          { opacity: 0, transform: "translate3d(-50%, -4px, 0)" }],
        out,
      ).finished,
    ]);
  });
  return { coverAt: COVER_AT, done: done.then(() => undefined) };
}
