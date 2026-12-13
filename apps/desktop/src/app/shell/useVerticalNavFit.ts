import { useLayoutEffect, useRef, useState, type RefObject } from "react";
/** Full targets first; reserve one overflow target only when height truly runs out. */
export function verticalNavCapacity(
  room: number,
  target: number,
  gap: number,
  padding: number,
  count: number,
  settingsRule: number,
): number {
  if (count * target + (count - 1) * gap + padding + settingsRule <= room) return count;
  return Math.max(1, Math.min(count - 1, Math.floor((room - padding + gap) / (target + gap))));
}
export function useVerticalNavFit(
  root: RefObject<HTMLElement | null>,
  enabled: boolean,
  count: number,
) {
  const [capacity, setCapacity] = useState(count);
  const rule = useRef(0);
  useLayoutEffect(() => {
    if (!enabled || !root.current) return;
    const element = root.current;
    const shell = element.closest<HTMLElement>('[data-scope="shell"][data-part="root"]');
    const stage = shell?.querySelector<HTMLElement>('[data-scope="shell"][data-part="stage"]');
    if (!shell || !stage) return;
    const measure = () => {
      const list = element.querySelector<HTMLElement>('[data-part="list"]');
      const item = list?.querySelector<HTMLElement>("a,button");
      if (!list || !item) return;
      const css = getComputedStyle(element),
        listCss = getComputedStyle(list);
      const gap = parseFloat(listCss.rowGap) || 4;
      const padding = parseFloat(css.paddingTop) + parseFloat(css.paddingBottom);
      const bounds = shell.getBoundingClientRect();
      if (!bounds.width || !shell.clientWidth || !shell.clientHeight) return;
      const scale = bounds.width / shell.clientWidth;
      const target = item.getBoundingClientRect().height / scale || 40;
      const top = (stage.getBoundingClientRect().top - bounds.top) / scale;
      const bottom = shell.clientHeight - 12;
      const room = Math.max(0, bottom - top);
      const settings = list.querySelector<HTMLElement>('[data-destination="settings"]');
      if (settings)
        rule.current = Math.max(0, settings.getBoundingClientRect().height / scale - target);
      const fits = verticalNavCapacity(room, target, gap, padding, count, rule.current);
      setCapacity(fits);
      const height =
        fits * target + (fits - 1) * gap + padding + (fits === count ? rule.current : 0);
      const header =
        ((element.parentElement?.getBoundingClientRect().top ?? bounds.top) - bounds.top) / scale;
      const offset = top - header + Math.max(0, (room - height) / 2);
      if (Number.isFinite(offset) && element.style.getPropertyValue("--hub-sysnav-top") !== `${offset}px`) {
        element.style.setProperty("--hub-sysnav-top", `${offset}px`);
      }
    };
    const observer = new ResizeObserver(measure);
    observer.observe(shell);
    observer.observe(stage);
    measure();
    return () => observer.disconnect();
  }, [root, enabled, count]);
  return capacity;
}
