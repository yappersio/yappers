import { useLayoutEffect, useRef, useState, type RefObject } from "react";

/** Keep the full decorated strip only while its natural contents fit. Remember
 * that budget while the menu is mounted, so resizing cannot oscillate layouts. */
export function useSwitcherFit(
  root: RefObject<HTMLElement | null>, enabled: boolean, forcedMenu: boolean, content: unknown,
): boolean {
  const required = useRef(0);
  const [menu, setMenu] = useState(false);
  useLayoutEffect(() => {
    if (root.current?.querySelector('.shell-spaces-menu[aria-expanded="true"]')) return;
    required.current = 0;
    setMenu(false);
  }, [root, content]);
  useLayoutEffect(() => {
    if (!enabled || forcedMenu) return;
    const element = root.current;
    const shell = element?.closest<HTMLElement>('[data-scope="shell"][data-part="root"]');
    if (!element || !shell) return;
    const measure = () => {
      // An open menu keeps its trigger and keyboard focus through live updates
      // or a resize. Its next closed measurement can restore the full strip.
      if (element.querySelector('.shell-spaces-menu[aria-expanded="true"]')) return;
      const width = shell.clientWidth;
      if (menu) {
        if (width >= required.current) setMenu(false);
        return;
      }
      const scroller = element.querySelector<HTMLElement>('[data-scroller]');
      if (!scroller) return;
      const clippedLabel = [...element.querySelectorAll<HTMLElement>('[data-part="label"], [data-part="name"]')]
        .some(label => label.clientWidth > 1 && label.scrollWidth > label.clientWidth + 1 &&
          getComputedStyle(label).overflowX !== "visible");
      const overflow = Math.max(scroller.scrollWidth - scroller.clientWidth,
        element.scrollWidth - element.clientWidth);
      if (clippedLabel || overflow > 1) {
        const gap = parseFloat(getComputedStyle(element).getPropertyValue('--hub-space-2')) || 8;
        required.current = clippedLabel ? Infinity : width + overflow + gap;
        setMenu(true);
      }
    };
    const observer = new ResizeObserver(measure);
    observer.observe(shell);
    observer.observe(element);
    for (const child of element.children) observer.observe(child);
    for (const label of element.querySelectorAll('[data-part="label"], [data-part="name"]')) observer.observe(label);
    let active = true;
    void document.fonts.ready.then(() => { if (active) measure(); });
    measure();
    return () => { active = false; observer.disconnect(); };
  }, [root, enabled, forcedMenu, content, menu]);
  return enabled && menu;
}
