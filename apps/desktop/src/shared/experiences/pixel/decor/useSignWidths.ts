import { useLayoutEffect, useState, type RefObject } from "react";

/** Each sign's natural width, cached by its content rather than the Space's live state. */
export function useSignWidths(list: RefObject<HTMLUListElement | null>) {
  const [widths, setWidths] = useState<Record<string, number>>({});
  useLayoutEffect(() => {
    const element = list.current!;
    const cache = new Map<string, { key: string; width: number }>();
    let live = true;
    let frame = 0;
    const schedule = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(measure);
    };
    const mutations = new MutationObserver(schedule);
    const observe = () => {
      mutations.observe(element, { childList: true });
      element.querySelectorAll('[data-part="label"]').forEach(sign => mutations.observe(sign,
        { childList: true, characterData: true, subtree: true }));
    };
    const measure = () => {
      if (!live) return;
      mutations.disconnect();
      const scale = element.getBoundingClientRect().width / element.offsetWidth || 1;
      const pending: { id: string; key: string; probe: HTMLElement }[] = [];
      const next: Record<string, number> = {};
      for (const entry of element.querySelectorAll<HTMLElement>("[data-item-id]")) {
        const id = entry.dataset.itemId!;
        const sign = entry.querySelector<HTMLElement>('[data-part="label"]');
        if (!sign) continue;
        const key = sign.textContent + ":" + sign.querySelectorAll("img,svg,i").length;
        if (cache.get(id)?.key === key) { next[id] = cache.get(id)!.width; continue; }
        const probe = sign.cloneNode(true) as HTMLElement;
        probe.dataset.signMeasure = "";
        probe.style.cssText = "position:absolute;visibility:hidden;display:flex;" +
          "inline-size:max-content;max-inline-size:none";
        probe.querySelectorAll<HTMLElement>('[data-part="name"]').forEach(name => {
          name.style.cssText = "display:block;max-inline-size:none;inline-size:max-content;" +
            "flex:none";
        });
        sign.parentElement!.append(probe);
        pending.push({ id, key, probe });
      }
      for (const { id, key, probe } of pending) {
        // And the plate's 1 px edge on each side, a shadow outside the sign's box.
        next[id] = Math.ceil(probe.getBoundingClientRect().width / scale) + 2;
        cache.set(id, { key, width: next[id] });
      }
      pending.forEach(({ probe }) => probe.remove());
      for (const id of cache.keys()) if (!(id in next)) cache.delete(id);
      observe();
      setWidths(previous => JSON.stringify(previous) === JSON.stringify(next) ? previous : next);
    };
    const fontsChanged = () => { cache.clear(); schedule(); };
    // The signs present at mount are measured before the first paint, again if fonts arrive.
    measure();
    if (document.fonts.status !== "loaded") void document.fonts.ready.then(fontsChanged);
    document.fonts.addEventListener("loadingdone", fontsChanged);
    return () => {
      live = false;
      cancelAnimationFrame(frame);
      mutations.disconnect();
      document.fonts.removeEventListener("loadingdone", fontsChanged);
    };
  }, [list]);
  return widths;
}
