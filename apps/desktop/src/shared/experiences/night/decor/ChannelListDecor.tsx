// The arrival light follows the category-owned track to the current station.

import { useEffect, useRef, type CSSProperties } from "react";
import { useStore } from "zustand";

import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { DecorSlotProps } from "../../../theme/decorSlots";
import { railTrainAnimation, rootZoom } from "../portal/layers";
import { onNightArrival } from "./ArrivalEffect";

/** The train's own length: it stops with its head at the stop's centre. */
const TRAIN_PX = 34;

export function ChannelListDecor({ accent }: DecorSlotProps["ChannelListDecor"]) {
  const root = useRef<HTMLDivElement>(null);
  const train = useRef<HTMLElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  useEffect(() => {
    if (reduced) return undefined;
    let running: Animation | null = null;
    const stop = onNightArrival(() => {
      const element = root.current;
      const light = train.current;
      const list = element?.closest('[data-scope="channel-list"][data-part="root"]');
      if (element === null || light === null || list == null) return;
      const row = list.querySelector<HTMLElement>('[aria-current="page"]');
      if (row === null) return;
      const top = element.getBoundingClientRect().top;
      const y = (row.getBoundingClientRect().top - top) / rootZoom()
        + row.offsetHeight / 2 - TRAIN_PX;
      running?.cancel();
      running = railTrainAnimation(light, Math.max(0, y));
    });
    return () => {
      stop();
      running?.cancel();
    };
  }, [reduced]);
  return (
    <div
      ref={root}
      data-scope="night-lines"
      data-part="root"
      data-decor=""
      aria-hidden="true"
      style={{ "--night-line": accent } as CSSProperties}
      className="hub-has-scope hub-scope-night-lines hub-has-part hub-part-root"
    >
      <i ref={train} data-scope="night-lines" data-part="train"
        className="hub-has-scope hub-scope-night-lines hub-has-part hub-part-train"
      />
    </div>
  );
}
