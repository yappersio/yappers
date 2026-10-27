import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { HorizontalNavFitMemory, type NavDestination } from "./horizontalNavFitModel";

const number = (value: string) => parseFloat(value) || 0;

/** Measure intrinsic entries against the header after the dock has yielded down to scrolling. */
export function useHorizontalNavFit(root: RefObject<HTMLElement | null>, enabled: boolean, content: string) {
  const [hidden, setHidden] = useState<readonly NavDestination[]>([]);
  const memory = useRef(new HorizontalNavFitMemory());
  useLayoutEffect(() => {
    memory.current = new HorizontalNavFitMemory();
    setHidden([]);
  }, [content]);
  useLayoutEffect(() => {
    const element = root.current;
    const header = element?.closest<HTMLElement>('header[data-part="titlebar"]');
    if (!enabled || !element || !header) return;
    let active = true;
    const dock = header.querySelector<HTMLElement>('[data-scope="switcher"][data-part="root"]');
    const measure = () => {
      if (!active || document.fonts.status !== "loaded" || !header.clientWidth) return;
      const scale = header.getBoundingClientRect().width / header.offsetWidth || 1;
      const outer = (node: HTMLElement) => {
        const css = getComputedStyle(node);
        return node.getBoundingClientRect().width / scale + number(css.marginLeft) + number(css.marginRight);
      };
      const inFlow = (node: HTMLElement) => {
        const css = getComputedStyle(node);
        return css.display !== "none" && css.position !== "absolute" && css.position !== "fixed";
      };
      const chrome = (node: HTMLElement) => {
        const css = getComputedStyle(node);
        return number(css.paddingLeft) + number(css.paddingRight) + number(css.borderLeftWidth) + number(css.borderRightWidth);
      };
      let dockFloor = 0;
      if (dock && inFlow(dock)) {
        const pixel = header.closest('[data-layout="pixel"]') !== null;
        const scroller = dock.querySelector<HTMLElement>('[data-scroller]');
        const actions = dock.querySelector<HTMLElement>('[data-part="actions"]');
        const entry = scroller?.querySelector<HTMLElement>('[data-part="entry"]');
        dockFloor = scroller
          ? chrome(dock) + (actions ? outer(actions) : 0) + chrome(scroller) +
            (entry ? Math.min(pixel ? 92 : 56, outer(entry)) : 0) +
            (pixel ? 16 : 0) + number(getComputedStyle(dock).columnGap)
          : chrome(dock) + [...dock.children].filter(node => node instanceof HTMLElement && inFlow(node))
            .reduce((sum, node) => sum + outer(node as HTMLElement), 0);
        if (dock.hasAttribute("data-empty-dock"))
          dockFloor = number(getComputedStyle(dock).getPropertyValue("--hub-empty-dock-min")) || dockFloor;
        dock.style.setProperty("--hub-header-dock-min", `${Math.ceil(dockFloor)}px`);
      }
      // Recurse only through grouping wrappers. Fixed controls retain their actual widths.
      const reserved = (node: HTMLElement): number => {
        if (node.hasAttribute("data-header-space")) return 0;
        if (node === element) return 0;
        if (node === dock) return dockFloor;
        const flexibleStatus = node.matches('[data-scope="shell"][data-part="status"]') &&
          number(getComputedStyle(node).flexGrow) > 0;
        if (!flexibleStatus && !node.contains(element) && !(dock && node.contains(dock))) return outer(node);
        const children = [...node.children].filter((child): child is HTMLElement => child instanceof HTMLElement && inFlow(child));
        const css = getComputedStyle(node);
        return chrome(node) + number(css.marginLeft) + number(css.marginRight) +
          children.reduce((sum, child) => sum + reserved(child), 0) +
          Math.max(0, children.length - 1) * number(css.columnGap);
      };
      const list = element.querySelector<HTMLElement>('[data-part="list"]');
      if (!list) return;
      const entries = [...list.children].filter((node): node is HTMLElement => node instanceof HTMLElement);
      const measurements = entries.filter(node => node.dataset.destination !== "overflow" && getComputedStyle(node).display !== "none")
        .map(node => ({ id: node.dataset.destination as NavDestination, width: outer(node) }));
      const trigger = entries.find(node => node.dataset.destination === "overflow");
      if (!trigger) return;
      const budget = header.getBoundingClientRect().width / scale - reserved(header) - chrome(element) - chrome(list);
      const next = memory.current.measure(measurements, budget, outer(trigger), number(getComputedStyle(list).columnGap));
      setHidden(previous => previous.join() === next.join() ? previous : next);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(header);
    for (const node of header.querySelectorAll<HTMLElement>('[data-part="root"], [data-destination], [data-part="actions"], [data-scope="lens-band"]')) observer.observe(node);
    const mutations = new MutationObserver(measure);
    mutations.observe(header, { childList: true, subtree: true, characterData: true });
    document.fonts.addEventListener("loadingdone", measure);
    void document.fonts.ready.then(measure);
    measure();
    return () => {
      active = false;
      observer.disconnect();
      mutations.disconnect();
      document.fonts.removeEventListener("loadingdone", measure);
      dock?.style.removeProperty("--hub-header-dock-min");
    };
  }, [root, enabled, content]);
  return enabled ? hidden : [];
}
