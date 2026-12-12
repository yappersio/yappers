// Fade the look's gradient and the Space name over the route change. The
// destination draws its own artwork once the switch reveals the stage.
import type { MobileSpaceSwitch, MobileSpaceSwitchContext } from "../../../theme/mobileKit";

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
  const height = doc.defaultView!.innerHeight;
  layer.classList.add("mobile-horizon-switch");

  const sky = part(doc, "mobile-horizon-switch-sky");
  const title = part(doc, "mobile-horizon-switch-title");
  title.textContent = to.label;
  title.dataset.userText = "";
  title.style.top = `${Math.round(height * 0.42)}px`;
  title.style.willChange = "transform, opacity";
  sky.style.willChange = "opacity";
  layer.append(sky, title);

  const at = (from: number, until: number) => ({
    delay: from,
    duration: until - from,
    easing: EASE,
    fill: "both" as const,
  });
  const cover = [
    sky.animate([{ opacity: 0 }, { opacity: 1 }], at(0, COVER_AT)),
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
      title.animate(
        [{ opacity: 1, transform: "translate3d(-50%, 0, 0)" },
          { opacity: 0, transform: "translate3d(-50%, -4px, 0)" }],
        out,
      ).finished,
    ]);
  });
  return { coverAt: COVER_AT, done: done.then(() => undefined) };
}
