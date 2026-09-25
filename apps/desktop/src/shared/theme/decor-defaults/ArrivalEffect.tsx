// Default arrival effect (design-system 2.7, 5.2): none beyond the message
// group's own fade and rise; packs add their one-shot highlight.

import type { RefObject } from "react";

export function ArrivalEffect(_props: { targetRef: RefObject<HTMLElement | null> }) {
  return null;
}
