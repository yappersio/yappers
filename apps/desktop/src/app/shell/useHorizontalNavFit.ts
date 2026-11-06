import { useLayoutEffect, useRef, useState, type RefObject } from "react";
import { flushSync } from "react-dom";
import { isRendered } from "../../shared/browser/isRendered";
import {
  FIT_TOLERANCE, fitNav, type NavDestination, type NavMeasurement,
} from "./horizontalNavFitModel";

import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { getThemePack } from "../../shared/theme/packRegistry";

type Fit = { icons: boolean; hidden: readonly NavDestination[] };
const FULL: Fit = { icons: false, hidden: [] };
const MORE = '[data-destination="overflow"] button';
const SHOWN = '[data-destination]:not([data-fit-hidden]) :is(a,button)';
const px = (value: string) => parseFloat(value) || 0;

/** An unpainted, out-of-flow copy of `node` beside it, for measuring states it is not in. */
function probe(node: HTMLElement, copy = node.cloneNode(true) as HTMLElement): HTMLElement {
  copy.inert = true;
  copy.setAttribute("aria-hidden", "true");
  copy.dataset.fitProbe = "";
  copy.style.cssText = "position:fixed;inset:0 auto auto 0;inline-size:max-content;" +
    "visibility:hidden;opacity:0;pointer-events:none";
  copy.querySelectorAll("[id]").forEach(child => child.removeAttribute("id"));
  node.after(copy);
  return copy;
}

function outer(node: Element | null, scale: number): number {
  if (!node) return 0;
  const css = getComputedStyle(node);
  return node.getBoundingClientRect().width / scale + px(css.marginLeft) + px(css.marginRight);
}

function chrome(node: Element): number {
  const css = getComputedStyle(node);
  return px(css.paddingLeft) + px(css.paddingRight) + px(css.borderLeftWidth) +
    px(css.borderRightWidth);
}

function inFlow(node: Element): boolean {
  const css = getComputedStyle(node);
  return css.display !== "none" && !["absolute", "fixed"].includes(css.position);
}

/** Every destination's width named and as an icon, and the "More" trigger's. */
export function readNavWidths(nav: HTMLElement, scale: number) {
  const copy = probe(nav);
  copy.querySelectorAll<HTMLElement>("[data-fit-hidden]").forEach(node => {
    node.removeAttribute("data-fit-hidden");
    node.style.removeProperty("display");
  });
  const widths = (mode: "labels" | "icons"): NavMeasurement[] => {
    copy.dataset.navMode = mode;
    // A named row shows the long count; an icon stacks its count outside the row's flow.
    for (const entry of copy.querySelectorAll<HTMLElement>("[data-nav-count]")) {
      const count = entry.querySelector('[data-scope="badge"][data-part="label"]');
      if (count && mode === "labels") count.textContent = entry.dataset.navCount!;
    }
    return [...copy.querySelectorAll<HTMLElement>("[data-destination]")]
      .filter(node => node.dataset.destination !== "overflow" && inFlow(node))
      .map(node => ({ id: node.dataset.destination as NavDestination,
        width: node.getBoundingClientRect().width / scale }));
  };
  const labels = widths("labels"), icons = widths("icons");
  const trigger = outer(copy.querySelector('[data-destination="overflow"]'), scale);
  copy.remove();
  return { labels, icons, trigger };
}

/** A deep copy of `node` whose scroller keeps only its first place: the floor's probe, without
 * copying every place (a street of sprites) only to drop them. */
function floorCopy(node: Node, scroller: Element): Node {
  if (!node.contains(scroller)) return node.cloneNode(true);
  const copy = node.cloneNode(false);
  let first = true;
  for (const child of node.childNodes) {
    const entry = node === scroller && child instanceof Element &&
      child.matches('[data-part="entry"]');
    if (entry && !first) continue;
    if (entry) first = false;
    copy.appendChild(floorCopy(child, scroller));
  }
  return copy;
}

/** The compact floor, or the full strip at a requested density. */
function readDockWidth(dock: HTMLElement, scale: number,
  mode: "floor" | "names" | "icons" = "floor"): number {
  const live = dock.querySelector("[data-scroller]");
  const copy = mode === "floor" && live ? probe(dock, floorCopy(dock, live) as HTMLElement)
    : probe(dock);
  copy.dataset.density = mode === "names" ? "names" : "icons";
  copy.removeAttribute("data-actions-open");
  const scroller = copy.querySelector("[data-scroller]");
  const entry = scroller?.querySelector(':scope > [data-part="entry"]') ?? null;
  const actions = copy.querySelector('[data-part="actions"]');
  const css = getComputedStyle(copy);
  // A positioned street of places has no gap between its rows; a flex row does.
  const gap = entry && actions && /flex|grid/.test(css.display) ? px(css.columnGap) : 0;
  const content = entry && scroller
    ? chrome(scroller) + outer(mode === "floor" ? entry : scroller, scale) : 0;
  const parts = chrome(copy) + content +
    outer(actions, scale) + gap;
  // A positioned street has no content width of its own; a flex row's equals its parts.
  const floor = Math.max(copy.getBoundingClientRect().width / scale, parts);
  copy.remove();
  return floor;
}

/** The room the row may take: the middle less its fixed neighbours and the dock's floor. */
function readBudget(nav: HTMLElement, middle: HTMLElement, dock: HTMLElement | null,
  floor: number, scale: number): number {
  const list = nav.querySelector('[data-part="list"]')!;
  const reserved = (node: Element): number => {
    if (node === nav) return chrome(nav) + chrome(list);
    if (node === dock) return floor;
    if (!node.contains(nav) && !(dock && node.contains(dock))) return outer(node, scale);
    const peers = [...node.children].filter(inFlow);
    return chrome(node) + peers.reduce((sum, child) => sum + reserved(child), 0) +
      Math.max(0, peers.length - 1) * px(getComputedStyle(node).columnGap);
  };
  return middle.getBoundingClientRect().width / scale - reserved(middle);
}

/**
 * What a destination's width depends on: its words and counts, and the look, density and fonts.
 * A route change that only moves the current page keeps it, so the probe is not built again.
 */
function widthsKey(nav: HTMLElement): string {
  const nodes = [...nav.querySelectorAll('a, button, [data-part="label"]')];
  const counts = [...nav.querySelectorAll<HTMLElement>("[data-nav-count]")].map(node => node.dataset.navCount);
  return [nav.textContent, counts.join(), document.documentElement.className,
    getComputedStyle(nav).getPropertyValue("--hub-nav-icon-size"),
    ...nodes.map(node => {
      const css = getComputedStyle(node);
      return [css.font, css.letterSpacing, css.padding, css.borderWidth, css.gap,
        css.minInlineSize].join();
    })].join(";");
}

/** Whether the applied look keeps the dock's names before the row's. */
function namesFirst(): boolean {
  return getThemePack(appliedAppearanceStore.getState().effective.experience)
    .headerDockPriority === "names";
}

/** Names while `labels` allows them and every name fits, then icons, then "More" takes
 * destinations one at a time. */
export function useHorizontalNavFit(
  root: RefObject<HTMLElement | null>, enabled: boolean, labels: boolean, content: string,
): Fit {
  const [fit, setFit] = useState<Fit>(FULL);
  const restoreFocus = useRef<string | null>(null);
  const remeasure = useRef(() => {});
  const measuredContent = useRef(content);
  useLayoutEffect(() => {
    if (!restoreFocus.current) return;
    const candidates = [...root.current?.querySelectorAll<HTMLElement>(restoreFocus.current) ?? []]
      .filter(node => isRendered(node));
    (candidates.find(node => node.getAttribute("aria-current") === "page") ?? candidates[0])
      ?.focus();
    restoreFocus.current = null;
  }, [root, fit]);
  useLayoutEffect(() => {
    const nav = root.current;
    const header = nav?.closest<HTMLElement>('header[data-part="titlebar"]');
    const middle = nav?.closest<HTMLElement>("[data-header-middle]");
    if (!enabled || !nav || !header || !middle) return;
    // The dock shares the header's lifetime: a new header (a look or layout change) remounts
    // this nav too, so the node found here stays the one to measure.
    const dock = header.querySelector<HTMLElement>('[data-region="switcher"]');
    let widths: ReturnType<typeof readNavWidths> | null = null;
    let measuredKey = "";
    let floor = 0, preferred = 0, allIcons = 0;
    let floorKey = "";
    let observed: Element | null = null;
    // What of the dock's content can move the floor, read without layout: its first place, how
    // many places and actions it holds and, where names come first, their text. A badge, a
    // ring or a tooltip appearing inside it changes none of these and measures nothing.
    let shapeFirst: Element | null = null, shapeKey = "";
    const reshaped = (): boolean => {
      if (!dock) return false;
      const first = dock.querySelector('[data-scroller] > [data-part="entry"]');
      const key = [dock.querySelectorAll('[data-scroller] > [data-part="entry"]').length,
        dock.querySelector('[data-part="actions"]')?.childElementCount,
        namesFirst() ? [...dock.querySelectorAll('[data-scope="switcher"][data-part="label"]')]
          .map(node => node.textContent).join() : ""].join();
      if (first === shapeFirst && key === shapeKey) return false;
      [shapeFirst, shapeKey] = [first, key];
      return true;
    };
    const measure = () => {
      if (!header.clientWidth) return;
      reshaped();
      const scale = header.getBoundingClientRect().width / header.offsetWidth || 1;
      const key = widthsKey(nav);
      if (!widths || key !== measuredKey) [widths, measuredKey] = [readNavWidths(nav, scale), key];
      const names = namesFirst();
      const docked = dock !== null && inFlow(dock);
      if (docked) {
        // The floor follows the Space it keeps and the closed actions: a hover that opens them
        // changes neither, so it never re-probes.
        const first = dock.querySelector('[data-scroller] > [data-part="entry"]');
        if (first !== observed) {
          if (observed) resize.unobserve(observed);
          if (first) resize.observe(first);
          observed = first;
        }
        const key = [dock.dataset.density, dock.dataset.presentation,
          names ? [...dock.querySelectorAll('[data-scope="switcher"][data-part="label"]')]
            .map(node => node.textContent).join() : "",
          first?.getBoundingClientRect().width,
          dock.querySelector('[data-part="actions"]')?.childElementCount].join();
        if (key !== floorKey) {
          [floor, floorKey] = [readDockWidth(dock, scale), key];
          preferred = names ? readDockWidth(dock, scale, "names") : floor;
          allIcons = names ? readDockWidth(dock, scale, "icons") : floor;
        }
      }
      // Written only when it changes, so the reads below never follow a style write of ours.
      const minimum = docked ? `${floor}px` : "";
      if (dock && dock.style.minInlineSize !== minimum) dock.style.minInlineSize = minimum;
      let budget = readBudget(nav, middle, docked ? dock : null, floor, scale);
      const gap = px(getComputedStyle(nav.querySelector('[data-part="list"]')!).columnGap);
      if (names && docked) {
        const iconWidth = widths.icons.reduce((sum, item) => sum + item.width + gap, -gap);
        const room = budget - iconWidth + FIT_TOLERANCE;
        const reserved = preferred - floor <= room ? preferred
          : allIcons - floor <= room ? allIcons : floor;
        budget -= Math.max(0, reserved - floor);
      }
      const named = widths.labels.reduce((sum, item) => sum + item.width + gap, -gap);
      const icons = !labels || named > budget + FIT_TOLERANCE;
      const next: Fit = {
        icons, hidden: icons ? fitNav(widths.icons, budget, widths.trigger, gap) : [],
      };
      const active = document.activeElement;
      const focused = active?.closest<HTMLElement>("[data-destination]")?.dataset.destination;
      const menu = nav.querySelector(MORE)?.getAttribute("aria-controls");
      const inMenu = !!menu && !!document.getElementById(menu)?.contains(active);
      if (next.hidden.includes(focused as NavDestination)) restoreFocus.current = MORE;
      else if ((focused === "overflow" || inMenu) && !next.hidden.length) {
        restoreFocus.current = SHOWN;
      }
      setFit(previous => previous.icons === next.icons &&
        previous.hidden.join() === next.hidden.join() ? previous : next);
    };
    const update = () => flushSync(measure);
    const restyled = () => { widths = null; floorKey = ""; update(); };
    const resize = new ResizeObserver(update);
    // Budget inputs only: never the row whose width this hook decides.
    for (const node of [header, middle, ...header.querySelectorAll(
      '[data-header-cluster], [data-scope="shell"][data-part="status"]')]) resize.observe(node);
    const dockContent = new MutationObserver(() => { if (reshaped()) update(); });
    if (dock) dockContent.observe(dock, { childList: true, subtree: true });
    const media = [matchMedia("(forced-colors: active)"), matchMedia("(prefers-contrast: more)")];
    document.fonts.addEventListener("loadingdone", restyled);
    media.forEach(query => query.addEventListener("change", restyled));
    remeasure.current = measure;
    measure();
    return () => {
      remeasure.current = () => {};
      resize.disconnect();
      dockContent.disconnect();
      document.fonts.removeEventListener("loadingdone", restyled);
      media.forEach(query => query.removeEventListener("change", restyled));
      dock?.style.removeProperty("min-inline-size");
    };
  }, [root, enabled, labels]);
  useLayoutEffect(() => {
    if (measuredContent.current === content) return;
    measuredContent.current = content;
    remeasure.current();
  }, [content]);
  return enabled ? fit : FULL;
}
