import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { SwitcherFitMemory, type SwitcherDensity } from "./switcherFitModel";
/** Remember each richer presentation's width budget to prevent resize oscillation. */
export function useSwitcherFit(
  root: RefObject<HTMLElement | null>,
  enabled: boolean,
  content: unknown,
): SwitcherDensity {
  const memory = useRef(new SwitcherFitMemory());
  const [density, setDensity] = useState<SwitcherDensity>("names");
  useLayoutEffect(() => {
    memory.current.reset();
    setDensity("names");
  }, [content]);
  useLayoutEffect(() => {
    if (!enabled) return;
    const element = root.current;
    if (!element) return;
    const measure = () => {
      if (document.fonts.status !== "loaded") return;
      const scroller = element.querySelector<HTMLElement>("[data-scroller]");
      if (!scroller || element.clientWidth === 0) return;
      const free = element.closest('header[data-region="banner"]')?.querySelector<HTMLElement>('[data-header-space]');
      const scale = element.getBoundingClientRect().width / element.offsetWidth || 1;
      const budget = element.clientWidth + (free?.getBoundingClientRect().width ?? 0) / scale;
      const gap = parseFloat(getComputedStyle(element).getPropertyValue("--hub-space-2")) || 8;
      let overflow = Math.max(
        scroller.scrollWidth - scroller.clientWidth,
        element.scrollWidth - element.clientWidth,
      );
      const clipped =
        density === "names" &&
        [...scroller.querySelectorAll<HTMLElement>('[data-part="label"], [data-part="name"]')].some(
          (label) =>
            label.clientWidth > 1 &&
            label.scrollWidth > label.clientWidth + 1 &&
            getComputedStyle(label).overflowX !== "visible",
        );
      if (density !== "icons") {
        const edge = scroller.getBoundingClientRect();
        const cutAtEdge = [...scroller.querySelectorAll<HTMLElement>('[data-part="label"]')].some(
          (label) => {
            const rect = label.getBoundingClientRect();
            return (
              rect.width > 1 &&
              rect.right > edge.left &&
              rect.left < edge.right &&
              (rect.left < edge.left - 1 || rect.right > edge.right + 1)
            );
          },
        );
        if (cutAtEdge) overflow = Math.max(overflow, 2);
      }
      setDensity(memory.current.measure(budget, overflow, clipped, gap));
    };
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    const freeSpace = element.closest('header[data-region="banner"]')?.querySelector<HTMLElement>('[data-header-space]');
    if (freeSpace) observer.observe(freeSpace);
    for (const child of element.children) observer.observe(child);
    for (const label of element.querySelectorAll('[data-part="label"], [data-part="name"]'))
      observer.observe(label);
    for (const entry of element.querySelectorAll('[data-part="entry"]')) observer.observe(entry);
    const scroller = element.querySelector<HTMLElement>("[data-scroller]");
    scroller?.addEventListener("scroll", measure, { passive: true });
    document.fonts.addEventListener("loadingdone", measure);
    const mutations = new MutationObserver(measure);
    mutations.observe(element, { childList: true, subtree: true });
    let active = true;
    void document.fonts.ready.then(() => {
      if (active) measure();
    });
    measure();
    return () => {
      active = false;
      observer.disconnect();
      scroller?.removeEventListener("scroll", measure);
      document.fonts.removeEventListener("loadingdone", measure);
      mutations.disconnect();
    };
  }, [root, enabled, content, density]);
  return enabled ? density : "names";
}
