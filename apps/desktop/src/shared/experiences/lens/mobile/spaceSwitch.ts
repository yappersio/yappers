import type { MobileSpaceSwitchContext, MobileSpaceSwitch } from "../../../theme/mobileKit";
import { userTextLang } from "../../../theme/userTextLang";
import { cachedMobileWorld } from "../../../ui/portal/mobileSwitchArt";
import { irisSvg } from "../portal/iris";

/** The phone's rack focus: the selected iris turns and opens; only transforms and opacity. */
export function spaceSwitch({ layer, to, origin, arrived }: MobileSpaceSwitchContext): MobileSpaceSwitch {
  const doc = layer.ownerDocument;
  const width = doc.defaultView!.innerWidth, height = doc.defaultView!.innerHeight;
  layer.classList.add("mobile-lens-switch");
  const cover = doc.createElement("div"); cover.className = "mobile-lens-switch-cover";
  const world = cachedMobileWorld(doc, to.place); if (world) cover.append(world);
  const iris = doc.createElement("div"); iris.className = "mobile-lens-switch-iris";
  iris.innerHTML = irisSvg(); // Trusted, pack-owned shape generator; no user text in SVG.
  const caption = doc.createElement("div"); caption.className = "mobile-lens-switch-caption";
  caption.textContent = to.label; caption.lang = userTextLang(to.label) ?? "en";
  layer.append(cover, iris, caption);
  const from = origin ? { x: origin.left + origin.width / 2, y: origin.top + origin.height / 2 } : { x: width / 2, y: height * .75 };
  const pose = (x: number, y: number, scale: number, angle: number) => `translate3d(${x - 48}px,${y - 48}px,0) rotate(${angle}deg) scale(${scale})`;
  const options = { duration: 320, easing: "cubic-bezier(.22,.8,.24,1)", fill: "both" as const };
  const animations = [
    cover.animate([{ opacity: 0 }, { opacity: 1, offset: .6 }, { opacity: 1 }], options),
    iris.animate([{ transform: pose(from.x, from.y, .45, -20), opacity: 1 },
      { transform: pose(width / 2, height * .44, 2.6, 30), opacity: 1 }], options),
    caption.animate([{ opacity: 0, transform: "translateY(6px)" }, { opacity: 1, transform: "translateY(0)" }], { ...options, delay: 140, duration: 180 }),
  ];
  const done = Promise.all([arrived, ...animations.map(animation => animation.finished)]).then(async () => {
    const out = { duration: 180, easing: options.easing, fill: "forwards" as const };
    await Promise.all([cover.animate([{ opacity: 1 }, { opacity: 0 }], out).finished,
      iris.animate([{ transform: pose(width / 2, height * .44, 2.6, 30), opacity: 1 },
        { transform: pose(width / 2, height * .44, 14, 50), opacity: 0 }], out).finished,
      caption.animate([{ opacity: 1 }, { opacity: 0 }], out).finished]);
  });
  return { coverAt: 210, done };
}
