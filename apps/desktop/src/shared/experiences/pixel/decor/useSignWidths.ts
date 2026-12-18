import { useLayoutEffect, useState, type RefObject } from "react";

/** The sign contents remembered per Space: its last two (a dot that comes and goes costs once). */
const KEPT_CONTENTS = 2;

type Pending = { id: string; key: string; sign: HTMLElement };

/** Each sign's natural width, cached by its content rather than the Space's live state. */
export function useSignWidths(list: RefObject<HTMLUListElement | null>) {
  const [widths, setWidths] = useState<Record<string, number>>({});
  useLayoutEffect(() => {
    const element = list.current!;
    const cache = new Map<string, { key: string; width: number }[]>();
    let live = true;
    // Probes in the document awaiting their layout, and the observer that reports it.
    let probes: HTMLElement[] = [];
    let probing: ResizeObserver | null = null;
    let frame: number | undefined;
    const mutations = new MutationObserver(() => later());
    const observe = () => {
      mutations.observe(element, { childList: true });
      element.querySelectorAll('[data-part="label"]').forEach(sign => mutations.observe(sign,
        { childList: true, characterData: true, subtree: true }));
    };
    /** Every sign's content, without layout: the known widths, and the signs to measure. */
    const collect = () => {
      const pending: Pending[] = [];
      const next: Record<string, number> = {};
      for (const entry of element.querySelectorAll<HTMLElement>("[data-item-id]")) {
        const id = entry.dataset.itemId!;
        const sign = entry.querySelector<HTMLElement>('[data-part="label"]');
        if (!sign) continue;
        const key = sign.textContent + ":" + sign.querySelectorAll("img,svg,i").length;
        const known = cache.get(id)?.find(kept => kept.key === key);
        if (known) next[id] = known.width;
        else pending.push({ id, key, sign });
      }
      return { pending, next };
    };
    const place = (pending: Pending[]) => pending.map(({ sign }) => {
      const probe = sign.cloneNode(true) as HTMLElement;
      probe.dataset.signMeasure = "";
      probe.style.cssText = "position:absolute;visibility:hidden;display:flex;" +
        "inline-size:max-content;max-inline-size:none";
      probe.querySelectorAll<HTMLElement>('[data-part="name"]').forEach(name => {
        name.style.cssText = "display:block;max-inline-size:none;inline-size:max-content;" +
          "flex:none";
      });
      sign.parentElement!.append(probe);
      return probe;
    });
    const read = (pending: Pending[], next: Record<string, number>) => {
      const scale = element.getBoundingClientRect().width / element.offsetWidth || 1;
      pending.forEach(({ id, key }, index) => {
        // And the plate's 1 px edge on each side, a shadow outside the sign's box.
        next[id] = Math.ceil(probes[index].getBoundingClientRect().width / scale) + 2;
        cache.set(id, [{ key, width: next[id] }, ...(cache.get(id) ?? [])]
          .slice(0, KEPT_CONTENTS));
      });
      probes.forEach(probe => probe.remove());
      probes = [];
    };
    const finish = (next: Record<string, number>) => {
      for (const id of cache.keys()) if (!(id in next)) cache.delete(id);
      observe();
      setWidths(previous => JSON.stringify(previous) === JSON.stringify(next) ? previous : next);
      // A sign that changed while its neighbours were measured is measured next.
      if (collect().pending.length > 0) later();
    };
    // A changed sign is measured where layout is done anyway (a resize observation of its probe),
    // never forcing one: the change was just committed and the page is not laid out yet.
    const later = () => {
      if (!live || probing) return;
      mutations.disconnect();
      const { pending, next } = collect();
      if (pending.length === 0) return finish(next);
      probes = place(pending);
      const observer = probing = new ResizeObserver(() => {
        observer.disconnect();
        // The switcher also observes the labels. Removing probes and
        // changing density during resize delivery invalidates that pass.
        // Keep the in-flight marker until the next frame so a second
        // notification cannot replace the probes awaiting measurement.
        frame = requestAnimationFrame(() => {
          frame = undefined;
          probing = null;
          if (!live) return;
          read(pending, next);
          finish(next);
        });
      });
      probes.forEach(probe => observer.observe(probe));
    };
    // The signs present at mount are measured before the first paint, again if fonts arrive.
    const now = () => {
      mutations.disconnect();
      const { pending, next } = collect();
      if (pending.length > 0) {
        probes = place(pending);
        read(pending, next);
      }
      finish(next);
    };
    const fontsChanged = () => { cache.clear(); later(); };
    now();
    if (document.fonts.status !== "loaded") void document.fonts.ready.then(fontsChanged);
    document.fonts.addEventListener("loadingdone", fontsChanged);
    return () => {
      live = false;
      probing?.disconnect();
      if (frame !== undefined) cancelAnimationFrame(frame);
      probes.forEach(probe => probe.remove());
      mutations.disconnect();
      document.fonts.removeEventListener("loadingdone", fontsChanged);
    };
  }, [list]);
  return widths;
}
