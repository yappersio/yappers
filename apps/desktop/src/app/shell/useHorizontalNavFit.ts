import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { fitNav, type NavDestination } from "./horizontalNavFitModel";

const number = (value: string) => parseFloat(value) || 0;
type Fit = { icons: boolean; hidden: readonly NavDestination[] };

/** Read both real skin presentations; the dock yields before navigation loses names. */
export function useHorizontalNavFit(
  root: RefObject<HTMLElement | null>, enabled: boolean, locale: string,
): Fit {
  const [fit, setFit] = useState<Fit>({ icons: false, hidden: [] });
  const restoreFocus = useRef(false);
  useLayoutEffect(() => {
    if (!restoreFocus.current) return;
    restoreFocus.current = false;
    root.current?.querySelector<HTMLButtonElement>('[data-destination="overflow"] button')?.focus();
  }, [root, fit]);
  useLayoutEffect(() => {
    const nav = root.current;
    const header = nav?.closest<HTMLElement>('header[data-part="titlebar"]');
    const list = nav?.querySelector<HTMLElement>('[data-part="list"]');
    if (!enabled || !nav || !header || !list) return;
    let active = true;
    let frame = 0;
    let dock: HTMLElement | null = null;
    const measure = () => {
      if (!active || document.fonts.status !== "loaded" || !header.clientWidth) return;
      dock = header.querySelector<HTMLElement>('[data-region="switcher"]');
      const styles = new Map<HTMLElement, CSSStyleDeclaration>();
      const css = (node: HTMLElement) => {
        if (!styles.has(node)) styles.set(node, getComputedStyle(node));
        return styles.get(node)!;
      };
      const scale = header.getBoundingClientRect().width / header.offsetWidth || 1;
      const outer = (node: HTMLElement) => node.getBoundingClientRect().width / scale +
        number(css(node).marginLeft) + number(css(node).marginRight);
      const chrome = (node: HTMLElement) => number(css(node).paddingLeft) +
        number(css(node).paddingRight) + number(css(node).borderLeftWidth) +
        number(css(node).borderRightWidth);
      const inFlow = (node: HTMLElement) => css(node).display !== "none" &&
        !["absolute", "fixed"].includes(css(node).position);
      let dockFloor = 0;
      if (dock && inFlow(dock)) {
        const scroller = dock.querySelector<HTMLElement>('[data-scroller]');
        const actions = dock.querySelector<HTMLElement>('[data-part="actions"]');
        const entry = scroller?.querySelector<HTMLElement>('[data-part="entry"]');
        const minimum = number(css(dock).getPropertyValue("--hub-dock-min-entry"));
        dockFloor = chrome(dock) + (actions ? outer(actions) : 0) +
          (scroller ? chrome(scroller) + (entry ? Math.min(minimum, outer(entry)) : 0) : 0) +
          (actions && entry ? number(css(dock).columnGap) : 0);
        if (!scroller && !actions) {
          const controls = [...dock.children].filter((child): child is HTMLElement =>
            child instanceof HTMLElement && inFlow(child));
          dockFloor = chrome(dock) + controls.reduce((sum, child) => sum + outer(child), 0) +
            Math.max(0, controls.length - 1) * number(css(dock).columnGap);
        }
        if (dock.hasAttribute("data-empty-dock") && actions) {
          const count = actions.querySelectorAll('[data-switcher-item]').length;
          dockFloor = chrome(dock) + chrome(actions) + count * minimum +
            Math.max(0, count - 1) * number(css(actions).columnGap);
        }
      }
      const reserved = (node: HTMLElement): number => {
        if (node === nav) return 0;
        if (node === dock) return dockFloor;
        if (!node.contains(nav) && !(dock && node.contains(dock))) return outer(node);
        const children = [...node.children].filter((child): child is HTMLElement =>
          child instanceof HTMLElement && inFlow(child));
        return chrome(node) + number(css(node).marginLeft) + number(css(node).marginRight) +
          children.reduce((sum, child) => sum + reserved(child), 0) +
          Math.max(0, children.length - 1) * number(css(node).columnGap);
      };
      const budget = header.getBoundingClientRect().width / scale - reserved(header) -
        chrome(nav) - chrome(list);
      // Read both actual skin layouts in an inert, invisible host. Remove it before observers
      // run: no trial React render, no visible flash and no retained duplicate controls.
      const probe = nav.cloneNode(true) as HTMLElement;
      probe.inert = true;
      probe.dataset.navMeasure = "";
      probe.setAttribute("aria-hidden", "true");
      probe.querySelectorAll("[id]").forEach(node => node.removeAttribute("id"));
      nav.after(probe);
      const widths = (mode: string) => {
        probe.dataset.navMode = mode;
        return [...probe.querySelectorAll<HTMLElement>('[data-destination]')]
          .filter(node => getComputedStyle(node).display !== "none")
          .map(node => ({ id: node.dataset.destination as NavDestination | "overflow",
            width: node.getBoundingClientRect().width / scale }));
      };
      const labels = widths("labels");
      const gap = number(css(list).columnGap);
      const total = labels.filter(item => item.id !== "overflow")
        .reduce((sum, item) => sum + item.width + gap, -gap);
      const icons = total > budget + 0.01;
      const measured = icons ? widths("icons") : labels;
      probe.remove();
      const trigger = measured.find(item => item.id === "overflow")?.width ?? 0;
      const items = measured.filter((item): item is { id: NavDestination; width: number } =>
        item.id !== "overflow");
      const hidden = icons ? fitNav(items, budget, trigger, gap) : [];
      const focused = document.activeElement?.closest<HTMLElement>("[data-destination]");
      if (focused && hidden.includes(focused.dataset.destination as NavDestination)) {
        restoreFocus.current = true;
      }
      if (dock && inFlow(dock)) {
        const value = `${Math.ceil(dockFloor)}px`;
        if (dock.style.getPropertyValue("--hub-header-dock-min") !== value) {
          dock.style.setProperty("--hub-header-dock-min", value);
        }
      }
      setFit(previous => previous.icons === icons && previous.hidden.join() === hidden.join()
        ? previous : { icons, hidden });
    };
    const schedule = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(measure);
    };
    const observer = new ResizeObserver(schedule);
    observer.observe(header);
    observer.observe(list);
    const mutations = new MutationObserver(schedule);
    mutations.observe(list, { childList: true, subtree: true, characterData: true });
    const dockNode = header.querySelector('[data-region="switcher"]');
    if (dockNode) mutations.observe(dockNode, { childList: true, subtree: true });
    document.fonts.addEventListener("loadingdone", schedule);
    void document.fonts.ready.then(() => { if (active) measure(); });
    measure();
    return () => {
      active = false;
      cancelAnimationFrame(frame);
      observer.disconnect();
      mutations.disconnect();
      document.fonts.removeEventListener("loadingdone", schedule);
      dock?.style.removeProperty("--hub-header-dock-min");
    };
  }, [root, enabled, locale]);
  return enabled ? fit : { icons: false, hidden: [] };
}
