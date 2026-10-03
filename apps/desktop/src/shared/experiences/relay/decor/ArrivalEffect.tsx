// Relay's arrival effect (design-system 4.6 "Arrival"; the mockup's
// `.grp.is-new::after`): a lime scan line sweeping across the arrived message
// group (`scaleX` 0 to 1, then fading), 60 ms after it lands. The line is a
// decorative layer laid into the group for the length of the sweep, then
// removed; nothing plays under reduced motion.

import { useEffect, useRef, type RefObject } from "react";

import { ARRIVAL_SCAN_DELAY, ARRIVAL_SCAN_KEYS, ARRIVAL_SCAN_MS, EASE } from "../portal/curves";
import { syncAnatomy } from "../../../ui/anatomy";

export function ArrivalEffect({ targetRef }: { targetRef: RefObject<HTMLElement | null> }) {
  const last = useRef<HTMLElement | null>(null);
  // The slot re-renders when its target changes; the ref is set in the
  // parent's layout effect, so it is read here, after it.
  useEffect(() => {
    const target = targetRef.current;
    if (target === null || target === last.current) return;
    last.current = target;
    if (document.documentElement.dataset.hubMotion === "reduced") return;
    const scan = target.ownerDocument.createElement("span");
    scan.dataset.scope = "relay-arrival";
    scan.dataset.part = "scan";
    syncAnatomy(scan);
    scan.dataset.decor = "";
    scan.setAttribute("aria-hidden", "true");
    if (getComputedStyle(target).position === "static") target.style.position = "relative";
    target.append(scan);
    const animation = scan.animate(
      ARRIVAL_SCAN_KEYS.map((key) => ({ offset: key.at, transform: `scaleX(${key.scale})`, opacity: key.opacity })),
      { duration: ARRIVAL_SCAN_MS, delay: ARRIVAL_SCAN_DELAY, easing: EASE.inOut, fill: "both" },
    );
    const remove = () => scan.remove();
    animation.finished.then(remove, remove);
  });
  return null;
}
