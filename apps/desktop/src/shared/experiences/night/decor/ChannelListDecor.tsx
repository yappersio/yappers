// Night Transit channel line decoration (design-system 4.2 "Transit line"):
// over the channel rows and their stops (the mockup's z 2), the train light
// that runs down the Space's line to the open channel's stop when a message
// arrives there. The line itself
// and its stops are the rows' own skin, drawn once; nothing here draws per
// frame, and the rows' geometry never changes.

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
      const list = element?.parentElement ?? null;
      if (element === null || light === null || list === null) return;
      const row = list.querySelector<HTMLElement>('[aria-current="page"]');
      const top = element.getBoundingClientRect().top;
      const y =
        row === null ? 300 : (row.getBoundingClientRect().top - top) / rootZoom() + row.offsetHeight / 2 - TRAIN_PX;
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
