import { useLayoutEffect, useState, type RefObject } from "react";

/** Retained Activity views release media and must re-enter the viewport before loading again. */
export function useVisibleAttachment(ref: RefObject<HTMLElement | null>, observed: RefObject<boolean>, identity: string): boolean {
  const [visible, setVisible] = useState(false);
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
