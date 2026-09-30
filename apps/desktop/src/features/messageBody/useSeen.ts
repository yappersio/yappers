// "Has this scrolled into view yet?" for the cards and embeds under a message (test round 1, T7 and
// T16): they ask for their preview only once they are about to be seen, so a long history that is
// only scrolled through asks for nothing it never shows. One-way: once seen, always seen (the
// answer is kept by the caches, so a card that leaves and comes back does not ask again). The
// margin starts the ask a little before the card enters, so the answer is often there when it does.

import { useCallback, useEffect, useRef, useState, type RefCallback } from "react";

/** How far outside the viewport counts as about to be seen. */
const ROOT_MARGIN = "240px";

export function useSeen<Element extends HTMLElement>(): {
  ref: RefCallback<Element>;
  seen: boolean;
} {
  const [seen, setSeen] = useState(false);
  const observer = useRef<IntersectionObserver | null>(null);

  const ref = useCallback((element: Element | null) => {
    observer.current?.disconnect();
    observer.current = null;
    if (element === null) return;
    // A page without observers (a test) has nothing to wait for.
    if (typeof IntersectionObserver === "undefined") {
      setSeen(true);
      return;
    }
    const watching = new IntersectionObserver(
      (entries) => {
        if (!entries.some((entry) => entry.isIntersecting)) return;
        setSeen(true);
        watching.disconnect();
      },
      { rootMargin: ROOT_MARGIN },
    );
    watching.observe(element);
    observer.current = watching;
  }, []);

  useEffect(() => () => observer.current?.disconnect(), []);
  return { ref, seen };
}
