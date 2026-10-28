import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { fitNav, type NavDestination } from "./horizontalNavFitModel";

const number = (value: string) => parseFloat(value) || 0;
type Fit = { icons: boolean; hidden: readonly NavDestination[] };

function readHeaderBudget(nav: HTMLElement, header: HTMLElement, list: HTMLElement,
  dock: HTMLElement | null) {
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
  const middle = nav.parentElement!;
  const peers = [...middle.children].filter((child): child is HTMLElement =>
    child instanceof HTMLElement && inFlow(child));
  const reserved = peers.reduce((sum, child) =>
    sum + (child === nav ? 0 : child === dock ? dockFloor : outer(child)), 0);
  return { dockFloor, scale, gap: number(css(list).columnGap),
    budget: outer(middle) - chrome(middle) - reserved -
      Math.max(0, peers.length - 1) * number(css(middle).columnGap) - chrome(nav) - chrome(list) };
}

function readNavFit(nav: HTMLElement, budget: number, scale: number, gap: number): Fit {
  // The probe always uses each mode's own badge text, independent of the live fit.
  const probe = nav.cloneNode(true) as HTMLElement;
  probe.inert = true;
  probe.dataset.navMeasure = "";
  probe.setAttribute("aria-hidden", "true");
  probe.querySelectorAll("[id]").forEach(node => node.removeAttribute("id"));
  nav.after(probe);
  const widths = (mode: string) => {
    probe.dataset.navMode = mode;
    for (const entry of probe.querySelectorAll<HTMLElement>('[data-nav-count]')) {
      const label = entry.querySelector('.hub-scope-badge.hub-part-label');
      const count = entry.dataset.navCount!;
      if (label) label.textContent = mode === "icons" && count.length > 1 ? "9+" : count;
    }
    return [...probe.querySelectorAll<HTMLElement>('[data-destination]')]
      .filter(node => getComputedStyle(node).display !== "none")
      .map(node => ({ id: node.dataset.destination as NavDestination | "overflow",
        width: node.getBoundingClientRect().width / scale }));
  };
  const labels = widths("labels");
  const total = labels.filter(item => item.id !== "overflow")
    .reduce((sum, item) => sum + item.width + gap, -gap);
  const icons = total > budget + 0.01;
  const measured = icons ? widths("icons") : labels;
  probe.remove();
  const trigger = measured.find(item => item.id === "overflow")?.width ?? 0;
  const items = measured.filter((item): item is { id: NavDestination; width: number } =>
    item.id !== "overflow");
  return { icons, hidden: icons ? fitNav(items, budget, trigger, gap) : [] };
}

/** Read both real skin presentations; the dock yields before navigation loses names. */
export function useHorizontalNavFit(
  root: RefObject<HTMLElement | null>, enabled: boolean, locale: string,
): Fit {
  const [fit, setFit] = useState<Fit>({ icons: false, hidden: [] });
  const restoreFocus = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (!restoreFocus.current) return;
    root.current?.querySelector<HTMLElement>(restoreFocus.current)?.focus();
    restoreFocus.current = null;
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
      const { dockFloor, scale, gap, budget } = readHeaderBudget(nav, header, list, dock);
      const next = readNavFit(nav, budget, scale, gap);
      const { hidden } = next;
      const focused = document.activeElement?.closest<HTMLElement>("[data-destination]");
      if (focused && hidden.includes(focused.dataset.destination as NavDestination)) {
        restoreFocus.current = '[data-destination="overflow"] button';
      } else if (focused?.dataset.destination === "overflow" && !hidden.length) {
        restoreFocus.current = '[aria-current="page"], [data-destination="home"] a';
      }
      if (dock && dockFloor) {
        const value = `${Math.ceil(dockFloor)}px`;
        if (dock.style.getPropertyValue("--hub-header-dock-min") !== value) {
          dock.style.setProperty("--hub-header-dock-min", value);
        }
      }
      setFit(previous => previous.icons === next.icons && previous.hidden.join() === hidden.join()
        ? previous : next);
      header.querySelectorAll(
        '[data-header-cluster], [data-scope="shell"][data-part="status"], ' +
        '[data-region="switcher"] [data-part="actions"]',
      ).forEach(node => observer.observe(node));
    };
    const schedule = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(measure);
    };
    const observer = new ResizeObserver(schedule);
    observer.observe(header);
    observer.observe(nav.parentElement!);
    observer.observe(list);
    const mutations = new MutationObserver(schedule);
    mutations.observe(list, { childList: true, subtree: true, characterData: true,
      attributes: true, attributeFilter: ["data-nav-count"] });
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
