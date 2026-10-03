// Default world backdrop (design-system 2.7, 5.3.1): the two world slots a
// portal swaps (A on screen, B for the destination), painted with the look's
// window colour only. It draws no place and runs no loop; experiences with a
// world (Open Sky, Night Transit, Horizon) bring their own backdrop.

import { useLayoutEffect, useRef } from "react";

import type { WorldBackdropProps } from "../../../shared/theme/decorSlots";
import { createWorldHandle } from "../../../shared/ui/portal/worldSlots";

export function WorldBackdrop({ route, handleRef }: WorldBackdropProps) {
  const slotA = useRef<HTMLDivElement>(null);
  const slotB = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    if (slotA.current === null || slotB.current === null) return undefined;
    handleRef(createWorldHandle([slotA.current, slotB.current]));
    return () => handleRef(null);
  }, [handleRef]);

  return (
    <div data-scope="world" data-part="root" data-route={route} data-decor="" aria-hidden="true"
      className="hub-has-scope hub-scope-world hub-has-part hub-part-root"
    >
      <div ref={slotA} data-scope="world" data-part="slot"
        className="hub-has-scope hub-scope-world hub-has-part hub-part-slot"
      />
      <div ref={slotB} data-scope="world" data-part="slot"
        className="hub-has-scope hub-scope-world hub-has-part hub-part-slot"
      />
    </div>
  );
}
