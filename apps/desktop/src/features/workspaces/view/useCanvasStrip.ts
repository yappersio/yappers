import { useEffect, useLayoutEffect, type RefObject } from "react";

/** A wheel "line" in pixels, for the rare device that reports lines. */
const LINE_PX = 16;

/**
 * The canvases' strip scrolls sideways (0.0.1 test #122): the mouse wheel's vertical turn moves
 * it while the pointer is over it (a trackpad's sideways swipe, a finger and the keyboard's Tab
 * already do), it carries `data-scroll-before` / `data-scroll-after` while there is more that
 * way (the edges fade), and the open canvas (`[aria-current="page"]`) scrolls into view.
 */
export function useCanvasStrip(ref: RefObject<HTMLElement | null>, currentId: string, count: number,
  reducedMotion: boolean): void {
  useLayoutEffect(() => {
    const strip = ref.current;
    if (strip === null) return undefined;
    const update = () => {
      const room = strip.scrollWidth - strip.clientWidth;
      const at = Math.abs(strip.scrollLeft);
      strip.toggleAttribute("data-scroll-before", room > 1 && at > 1);
      strip.toggleAttribute("data-scroll-after", room > 1 && at < room - 1);
    };
    const wheel = (event: WheelEvent) => {
      if (event.ctrlKey || event.shiftKey || Math.abs(event.deltaX) >= Math.abs(event.deltaY)) return;
      const room = strip.scrollWidth - strip.clientWidth;
      if (room <= 1) return;
      const unit = event.deltaMode === 1 ? LINE_PX : event.deltaMode === 2 ? strip.clientWidth : 1;
      const before = strip.scrollLeft;
      strip.scrollLeft = before + event.deltaY * unit;
      // At either end the wheel goes on to the column.
      if (strip.scrollLeft !== before) event.preventDefault();
    };
    strip.addEventListener("scroll", update, { passive: true });
    strip.addEventListener("wheel", wheel, { passive: false });
    const observer = new ResizeObserver(update);
    observer.observe(strip);
    for (const child of strip.children) observer.observe(child);
    update();
    return () => {
      strip.removeEventListener("scroll", update);
      strip.removeEventListener("wheel", wheel);
      observer.disconnect();
    };
  }, [ref, count]);

  useEffect(() => {
    const current = ref.current?.querySelector<HTMLElement>('[aria-current="page"]');
    current?.scrollIntoView({ block: "nearest", inline: "nearest", behavior: reducedMotion ? "auto" : "smooth" });
  }, [ref, currentId, reducedMotion]);
}
