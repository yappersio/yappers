import { useLayoutEffect, useRef, useState, type RefObject } from "react";

/**
 * Retained Activity views release media and must re-enter the viewport before loading again.
 * `onLeave` runs when the element is out of the viewport, or its view is hidden or gone.
 */
export function useVisibleAttachment(
  ref: RefObject<HTMLElement | null>, observed: RefObject<boolean>, identity: string, onLeave?: () => void,
): boolean {
  const [visible, setVisible] = useState(false);
  const leave = useRef(onLeave);
  leave.current = onLeave;
  useLayoutEffect(() => () => leave.current?.(), []);
  useLayoutEffect(() => {
    setVisible(false);
    observed.current = false;
    const element = ref.current;
    if (element === null || typeof IntersectionObserver === "undefined") return undefined;
    let live = true;
    const observer = new IntersectionObserver(([entry]) => {
      if (!live) return;
      observed.current = entry?.isIntersecting ?? false;
      setVisible(observed.current);
      if (!observed.current) leave.current?.();
    });
    observer.observe(element);
    return () => {
      live = false;
      observed.current = false;
      for (const image of element.querySelectorAll("img")) {
        if (image.getAttribute("src")?.startsWith("blob:")) image.removeAttribute("src");
      }
      observer.disconnect();
    };
  }, [ref, observed, identity]);
  return visible;
}
