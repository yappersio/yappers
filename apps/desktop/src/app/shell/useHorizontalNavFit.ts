import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { flushSync } from "react-dom";
import { fitNav, type NavDestination } from "./horizontalNavFitModel";

const number = (value: string) => parseFloat(value) || 0;
type Fit = { ready: boolean; icons: boolean; hidden: readonly NavDestination[] };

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
  const middle = nav.closest<HTMLElement>('[data-header-middle]')!;
  const reserved = (node: HTMLElement): number => {
    if (node === nav) return 0;
    if (node === dock) return dockFloor;
    if (!node.contains(nav) && !(dock && node.contains(dock))) return outer(node);
    const peers = [...node.children].filter((child): child is HTMLElement =>
      child instanceof HTMLElement && inFlow(child));
    return chrome(node) + peers.reduce((sum, child) => sum + reserved(child), 0) +
      Math.max(0, peers.length - 1) * number(css(node).columnGap);
  };
  return { dockFloor, scale, gap: number(css(list).columnGap),
    budget: outer(middle) - reserved(middle) - chrome(nav) - chrome(list) };
}

function readNavWidths(nav: HTMLElement, scale: number) {
  const probe = nav.cloneNode(true) as HTMLElement;
  probe.inert = true;
  probe.dataset.navMeasure = "";
  probe.setAttribute("aria-hidden", "true");
  probe.style.cssText = "position:fixed;inset:0 auto auto 0;inline-size:max-content;" +
    "visibility:hidden;opacity:0;pointer-events:none";
  probe.querySelectorAll("[id]").forEach(node => node.removeAttribute("id"));
  probe.querySelectorAll<HTMLElement>("[data-fit-hidden]").forEach(node => {
    node.removeAttribute("data-fit-hidden");
    node.removeAttribute("aria-hidden");
    node.inert = false;
    node.style.removeProperty("display");
  });
  nav.after(probe);
  const widths = (mode: string) => {
    probe.dataset.navMode = mode;
    for (const entry of probe.querySelectorAll<HTMLElement>('[data-nav-count]')) {
      const label = entry.querySelector('.hub-scope-badge.hub-part-label');
      const count = entry.dataset.navCount!;
      if (label) label.textContent = mode === "icons" && count.length > 1 ? "9+" : count;
    }
    return [...probe.querySelectorAll<HTMLElement>('[data-destination]')]
      .filter(node => node.dataset.destination !== "overflow" &&
        getComputedStyle(node).display !== "none")
      .map(node => ({ id: node.dataset.destination as NavDestination,
        width: node.getBoundingClientRect().width / scale }));
  };
  const labels = widths("labels"), icons = widths("icons");
  const trigger = probe.querySelector<HTMLElement>('[data-destination="overflow"]')!
    .getBoundingClientRect().width / scale;
  probe.remove();
  return { labels, icons, trigger };
}

/** Read both real skin presentations; the dock yields before navigation loses names. */
export function useHorizontalNavFit(
  root: RefObject<HTMLElement | null>, enabled: boolean, content: string,
): Fit {
  const [fit, setFit] = useState<Fit>({ ready: false, icons: false, hidden: [] });
  const restoreFocus = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (!restoreFocus.current || !fit.ready) return;
    const candidates = [...(root.current?.querySelectorAll<HTMLElement>(restoreFocus.current) ?? [])]
      .filter(node => node.checkVisibility({ visibilityProperty: true, opacityProperty: true }));
    (candidates.find(node => node.getAttribute("aria-current") === "page") ?? candidates[0])?.focus();
    restoreFocus.current = null;
  }, [root, fit]);
  useLayoutEffect(() => {
    const nav = root.current;
    const header = nav?.closest<HTMLElement>('header[data-part="titlebar"]');
    const list = nav?.querySelector<HTMLElement>('[data-part="list"]');
    if (!enabled || !nav || !header || !list) return;
    let active = true;
    let dock: HTMLElement | null = null;
    let table: ReturnType<typeof readNavWidths> | null = null;
    let measuredAt = "";
    const measure = () => {
      if (!active || document.fonts.status !== "loaded" || !header.clientWidth) return;
      dock = header.querySelector<HTMLElement>('[data-region="switcher"]');
      const { dockFloor, scale, gap, budget } = readHeaderBudget(nav, header, list, dock);
      const styles = [...list.querySelectorAll('a,button,[data-nav-name]')].map(node => {
        const css = getComputedStyle(node);
        return [css.fontFamily, css.fontSize, css.fontWeight, css.letterSpacing,
          css.padding, css.borderWidth, css.gap, css.minInlineSize, css.maxInlineSize].join();
      }).join(";");
      const glyphSize = getComputedStyle(nav).getPropertyValue("--hub-nav-icon-size");
      const key = [header.clientWidth, document.documentElement.className, glyphSize, styles].join(":");
      if (!table || measuredAt !== key) { table = readNavWidths(nav, scale); measuredAt = key; }
      const labelled = table.labels.reduce((sum, item) => sum + item.width + gap, -gap);
      const icons = labelled > budget + .01;
      const next: Fit = { ready: true, icons,
        hidden: icons ? fitNav(table.icons, budget, table.trigger, gap) : [] };
      const { hidden } = next;
      const focused = document.activeElement?.closest<HTMLElement>("[data-destination]");
      if (focused && hidden.includes(focused.dataset.destination as NavDestination)) {
        restoreFocus.current = '[data-destination="overflow"] button';
      } else if (focused?.dataset.destination === "overflow" && !hidden.length) {
        restoreFocus.current = '[data-destination]:not([data-fit-hidden]) :is(a,button)';
      }
      if (dock && dockFloor) {
        const value = `${dockFloor}px`;
        if (dock.style.getPropertyValue("--hub-header-dock-min") !== value) {
          dock.style.setProperty("--hub-header-dock-min", value);
        }
      }
      setFit(previous => previous.ready && previous.icons === next.icons &&
        previous.hidden.join() === hidden.join()
        ? previous : next);
      header.querySelectorAll(
        '[data-header-cluster], [data-scope="shell"][data-part="status"], ' +
        '[data-region="switcher"] [data-part="actions"]',
      ).forEach(node => observer.observe(node));
    };
    const update = () => flushSync(measure);
    const observer = new ResizeObserver(update);
    observer.observe(header);
    // Observe budget inputs, not the list whose width this hook changes.
    observer.observe(nav.closest('[data-header-middle]')!);
    const mutations = new MutationObserver(update);
    const dockNode = header.querySelector('[data-region="switcher"]');
    if (dockNode) mutations.observe(dockNode, { childList: true, subtree: true });
    const fontsChanged = () => { table = null; update(); };
    document.fonts.addEventListener("loadingdone", fontsChanged);
    const media = [matchMedia("(forced-colors: active)"), matchMedia("(prefers-contrast: more)")];
    media.forEach(query => query.addEventListener("change", fontsChanged));
    void document.fonts.ready.then(() => { if (active) measure(); });
    if (document.fonts.status !== "loaded") setFit(previous => ({ ...previous, ready: false }));
    measure();
    return () => {
      active = false;
      observer.disconnect();
      mutations.disconnect();
      document.fonts.removeEventListener("loadingdone", fontsChanged);
      media.forEach(query => query.removeEventListener("change", fontsChanged));
      dock?.style.removeProperty("--hub-header-dock-min");
    };
  }, [root, enabled, content]);
  return enabled ? fit : { ready: true, icons: false, hidden: [] };
}
