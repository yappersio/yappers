// A phone keeps its side panel closed until it is asked for. What fills it (a Space's member list,
// each row measured) is built when the panel opens or a finger starts to draw it in, not while the
// channel it belongs to is opening.

import { useEffect, useState } from "react";

import { isMobileRuntime } from "../shared/platform/mobileRuntime";

const DRAWN = "hub:mobile-panel-drawn";

/** The person started to draw the right panel in. */
export function announcePanelDrawn(): void {
  window.dispatchEvent(new Event(DRAWN));
}

/** Whether the panel's content is needed: always on desktop; on a phone from its first opening on. */
export function usePanelWanted(shown: boolean): boolean {
  const [wanted, setWanted] = useState(() => !isMobileRuntime());
  if (shown && !wanted) setWanted(true);
  useEffect(() => {
    if (wanted) return undefined;
    const drawn = () => setWanted(true);
    window.addEventListener(DRAWN, drawn);
    return () => window.removeEventListener(DRAWN, drawn);
  }, [wanted]);
  return wanted || shown;
}
