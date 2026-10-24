// Horizon's Space switch on the phone (the desktop portal's beacon and world swap, in 560 ms): the
// pressed beacon rises to the crown under the app bar, the destination's world opens from there
// as a widening circle, its name stands on the horizon in wide caps, and once the route has put the
// destination on the stage under it (navigated at `coverAt`), the world fades onto it. Transform and
// opacity only. The circular window scales with its content counter-scaled; its clip stays static.
// Without the destination's world already baked, the sky gradient stands in.

import type { MobileSpaceSwitch, MobileSpaceSwitchContext } from "../../../theme/mobileKit";
import { textures } from "../../../ui/portal/textureCache";
import { currentWorldTarget } from "../../../ui/portal/worldBakeQueue";
import { WORLD_BLEED } from "../geometry";
import { horizonKey, paintWorld } from "../world";

const DURATION = 560;
const COVER_AT = 300;
const BEACON = 56;
const EASE = "cubic-bezier(.2,.8,.2,1)";

function part(doc: Document, className: string): HTMLDivElement {
  const element = doc.createElement("div");
  element.className = className;
  return element;
}

export function spaceSwitch({ layer, to, origin, arrived }: MobileSpaceSwitchContext): MobileSpaceSwitch {
  const doc = layer.ownerDocument;
  const view = doc.defaultView!;
  const width = view.innerWidth;
  const height = view.innerHeight;
  const crown = { x: width / 2, y: Math.round(height * 0.2) };
  const start = origin === null
    ? { x: width / 2, y: height - BEACON }
    : { x: origin.left + origin.width / 2, y: origin.top + origin.height / 2 };
  layer.classList.add("mobile-horizon-switch");

  const target = currentWorldTarget();
  const key = horizonKey("horizon-world", to.place, target);
  const world = doc.createElement("canvas");
  world.className = "mobile-horizon-switch-world";
  Object.assign(world.style, {
    top: `${-WORLD_BLEED.top}px`,
    width: `${target.width}px`,
    height: `${target.height + WORLD_BLEED.top + WORLD_BLEED.bottom}px`,
  });
  // Only a world already baked is shown: baking one now would cost frames the switch needs.
  if (textures.has(key)) void paintWorld(world, key, textures);
  const sky = part(doc, "mobile-horizon-switch-sky");
  const veil = part(doc, "mobile-horizon-switch-veil");
  const beacon = part(doc, "mobile-horizon-switch-beacon");
  beacon.append(part(doc, "mobile-horizon-beacon-halo"), part(doc, "mobile-horizon-beacon-sun"));
  const title = part(doc, "mobile-horizon-switch-title");
  title.textContent = to.label;
  title.dataset.userText = "";
  title.style.top = `${crown.y + 40}px`;
  const reveal = part(doc, "mobile-horizon-switch-reveal");
  const inside = part(doc, "mobile-horizon-switch-inside");
  Object.assign(reveal.style, { inset: "0 auto auto 0", width: "96px", height: "96px", borderRadius: "50%", transformOrigin: "0 0" });
  Object.assign(inside.style, { position: "absolute", width: `${width}px`, height: `${height}px`, transformOrigin: "0 0" });
  inside.append(sky, world);
  reveal.append(inside);
  layer.append(veil, reveal, beacon, title);

  const at = (from: number, until: number) => ({ delay: from, duration: until - from, easing: EASE, fill: "both" as const });
  // Sample a matched pair of transforms, as the desktop toolkit's T4 lens does.
  const opening = Array.from({ length: 33 }, (_, index) => {
    const scale = Math.max(.001, index / 32 * Math.hypot(width, height) / 48);
    return { offset: index / 32, transform: `translate(${crown.x - 48 * scale}px,${crown.y - 48 * scale}px) scale(${scale})` };
  });
  const picture = opening.map((frame, index) => {
    const scale = Math.max(.001, index / 32 * Math.hypot(width, height) / 48);
    return { offset: frame.offset, transform: `matrix(${1 / scale},0,0,${1 / scale},${48 - crown.x / scale},${48 - crown.y / scale})` };
  });
  const place = (point: { x: number; y: number }, scale: number) =>
    `translate3d(${point.x - BEACON / 2}px, ${point.y - BEACON / 2}px, 0) scale(${scale})`;
  // Cover: the veil, the beacon's rise to the crown, the world opening from it, the name.
  const cover = [
    veil.animate([{ opacity: 0 }, { opacity: 1 }], at(0, 200)),
    beacon.animate([{ transform: place(start, 0.7), opacity: 0.6 }, { transform: place(crown, 1.15), opacity: 1 }], at(0, 280)),
    reveal.animate(opening, at(170, 420)),
    inside.animate(picture, at(170, 420)),
    title.animate([{ opacity: 0, transform: "translate3d(-50%, 8px, 0)" }, { opacity: 1, transform: "translate3d(-50%, 0, 0)" }], at(200, 330)),
  ];
  // Reveal, once the destination is on the stage and the cover has played: everything fades onto it.
  const settled = Promise.all([arrived, ...cover.map((animation) => animation.finished)]);
  const done = settled.then(() => {
    const out = { duration: DURATION - 420, easing: EASE, fill: "forwards" as const };
    return Promise.all([
      veil.animate([{ opacity: 1 }, { opacity: 0 }], out).finished,
      reveal.animate([{ opacity: 1 }, { opacity: 0 }], out).finished,
      beacon.animate([{ transform: place(crown, 1.15), opacity: 1 }, { transform: place(crown, 2.6), opacity: 0 }], out).finished,
      title.animate([{ opacity: 1, transform: "translate3d(-50%, 0, 0)" }, { opacity: 0, transform: "translate3d(-50%, -4px, 0)" }], out).finished,
    ]);
  });
  return { coverAt: COVER_AT, done: done.then(() => undefined) };
}
