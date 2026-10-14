import type { MobileSpaceSwitch, MobileSpaceSwitchContext } from "../../../theme/mobileKit";
import { userTextLang } from "../../../theme/userTextLang";
import { cachedMobileWorld } from "../../../ui/portal/mobileSwitchArt";

/** Four prebuilt city blocks land in steps; the sign drops, then the destination is revealed. */
export function spaceSwitch({ layer, to, origin, arrived }: MobileSpaceSwitchContext): MobileSpaceSwitch {
  const doc = layer.ownerDocument;
  const sprite = origin ? doc.elementFromPoint(origin.left + origin.width / 2, origin.top + origin.height / 2)
    ?.closest("button")?.querySelector("[data-scope='pixel-sprite']")?.cloneNode(true) : null;
  layer.classList.add("mobile-pixel-switch");
  const cover = doc.createElement("div"); cover.className = "mobile-pixel-switch-cover";
  const city = cachedMobileWorld(doc, to.place); if (city) cover.append(city);
  const blocks = Array.from({ length: 4 }, (_, index) => {
    const block = doc.createElement("div"); block.className = "mobile-pixel-switch-block";
    block.style.left = `${index * 25}%`; layer.append(block); return block;
  });
  const sign = doc.createElement("div"); sign.className = "mobile-pixel-switch-sign";
  if (sprite) sign.append(sprite);
  const title = doc.createElement("span"); title.textContent = to.label; title.lang = userTextLang(to.label) ?? "en"; sign.append(title);
  layer.append(cover, sign);
  const options = { duration: 220, easing: "steps(4, jump-end)", fill: "both" as const };
  const coverRuns = blocks.map((block,index) => block.animate(
    [{ transform: "translateY(-100%)" }, { transform: "translateY(0)" }], { ...options, delay: index * 24 }));
  const picture = cover.animate([{ opacity: 0 }, { opacity: 1 }], { ...options, delay: 220, duration: 80 });
  const plate = sign.animate([{ transform: "translateY(-40px)", opacity: 0 }, { transform: "translateY(0)", opacity: 1 }], { ...options, delay: 100 });
  const done = Promise.all([arrived, picture.finished, plate.finished, ...coverRuns.map(run => run.finished)]).then(async () => {
    await Promise.all([cover.animate([{ opacity: 1 }, { opacity: 0 }], { ...options, duration: 180 }).finished,
      sign.animate([{ transform: "translateY(0)", opacity: 1 }, { transform: "translateY(12px)", opacity: 0 }], { ...options, duration: 180 }).finished,
      ...blocks.map((block,index) => block.animate([{ transform: "translateY(0)" }, { transform: "translateY(100%)" }],
        { ...options, delay: index * 16, duration: 180 }).finished)]);
  });
  return { coverAt: 300, done };
}
