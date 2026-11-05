import { useEffect, useRef } from "react";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import { activePageEffects } from "../../../ui/effects/ShaderLayer";
import type { PageEffect } from "../../../ui/effects/pageEffect";
import { portalStore } from "../../../ui/portal/portalStore";

export function ArrivalEffect({ targetRef }: DecorSlotProps["ArrivalEffect"]) {
  const last = useRef<HTMLElement | null>(null), run = useRef<PageEffect | null>(null);
  useEffect(() => {
    const target = targetRef.current, owner = activePageEffects;
    if (!target || target === last.current) return;
    last.current = target;
    if (!owner || owner.busy || portalStore.getState().phase !== "idle") return;
    const effect = run.current = owner.begin(target, true);
    void effect.reveal().catch(() => effect.dispose());
  });
  // Settle at once on unmount, and forget the target, so a remount (StrictMode, a list that
  // re-mounts the slot) plays the arrival again instead of skipping it as already seen.
  useEffect(() => () => { run.current?.dispose(); run.current = null; last.current = null; }, []);
  return null;
}
