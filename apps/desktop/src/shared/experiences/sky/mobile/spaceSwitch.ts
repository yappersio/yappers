import type { MobileSpaceSwitch, MobileSpaceSwitchContext } from "../../../theme/mobileKit";
import { userTextLang } from "../../../theme/userTextLang";
import { cachedMobileWorld } from "../../../ui/portal/mobileSwitchArt";

/** Cloud fly-through: two static cloud banks cover the route, then part around its place. */
export function spaceSwitch({ layer, to, arrived }: MobileSpaceSwitchContext): MobileSpaceSwitch {
  const doc = layer.ownerDocument;
  const cover = doc.createElement("div"); cover.className = "mobile-sky-switch-cover";
  const art = cachedMobileWorld(doc, to.place); if (art) cover.append(art);
  const title = doc.createElement("div"); title.className = "mobile-sky-switch-title";
  title.textContent = to.label; title.lang = userTextLang(to.label) ?? "en";
  const clouds = ["left", "right"].map(side => {
    const bank = doc.createElement("div"); bank.className = `mobile-sky-switch-cloud mobile-sky-switch-${side}`; return bank;
  });
  layer.append(cover, ...clouds, title);
  const options = { duration: 260, easing: "cubic-bezier(.16,1,.3,1)", fill: "both" as const };
  const inbound = clouds.map((cloud, index) => cloud.animate([
    { transform: `translateX(${index === 0 ? "-90%" : "90%"}) scale(1)`, opacity: .7 },
    { transform: "translateX(0) scale(1.15)", opacity: 1 },
  ], options));
  const picture = cover.animate([{ opacity: 0 }, { opacity: 1 }], { ...options, delay: 140, duration: 120 });
  const name = title.animate([{ transform: "translateY(8px)", opacity: 0 }, { transform: "translateY(0)", opacity: 1 }],
    { ...options, delay: 160, duration: 100 });
  const done = Promise.all([arrived, picture.finished, name.finished, ...inbound.map(animation => animation.finished)]).then(async () => {
    await Promise.all([...clouds.map((cloud, index) => cloud.animate([
      { transform: "translateX(0) scale(1.15)", opacity: 1 },
      { transform: `translateX(${index === 0 ? "-95%" : "95%"}) scale(1.3)`, opacity: 0 },
    ], { ...options, duration: 260 }).finished),
    cover.animate([{ opacity: 1 }, { opacity: 0 }], { ...options, duration: 260 }).finished,
    title.animate([{ opacity: 1 }, { opacity: 0 }], { ...options, duration: 180 }).finished]);
  });
  return { coverAt: 260, done };
}
