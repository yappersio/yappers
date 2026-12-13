// Open Sky's Space peek (design-system 4.1 "Peek", 9.5; the mockup's `.peek`):
// hovering a place window opens a cream card onto it, 18 px before the
// window with a nub under the window's centre. Its picture is the place
// through a wider window (the mockup's peek framing), opening like an iris
// from under the nub and darkened towards its foot, where the Space's name
// sits in Monda; below it, real facts only: the channel count, the unread
// total when the channel list is cached, voice when this device is in it,
// and ownership. Nothing is guessed (online counts and sync peers are not
// known here, so they are not shown).

import { Hash, MessageCircle, RefreshCw, ShieldCheck, Volume2, type LucideIcon } from "lucide-react";
import { useLayoutEffect, useRef, type CSSProperties } from "react";
import { useStore } from "zustand";

import { peekLeadFact } from "../../../../app/shell/syncingSpaceModel";
import { useI18n } from "../../../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { SpacePeekProps } from "../../../theme/decorSlots";
import { peekIrisAnimation } from "../portal/layers";
import { PlaceView } from "./SpaceSwitcher";

/** The peek picture's box (the mockup's `.peek__win`: 240 x 128). */
const PICTURE = { w: 240, h: 128 } as const;
/** The card starts this far before the window (`showPeek`: `rect.left - 18`). */
const LEAD = 18;
/** The card's padding around the picture (`.peek`, 8 px). */
const PAD = 8;

export function SpacePeek({ item, anchor }: SpacePeekProps) {
  const { messages } = useI18n();
  const picture = useRef<HTMLDivElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  const current = anchor?.getAttribute("aria-current") === "page";
  // The nub sits under the window's centre: the current window is 42 px, the others 36.
  const nub = LEAD + (current ? 42 : 36) / 2;
  useLayoutEffect(() => {
    if (reduced || matchMedia("(prefers-reduced-motion: reduce)").matches || picture.current === null) return undefined;
    const iris = peekIrisAnimation(picture.current, nub - PAD);
    return () => iris.cancel();
  }, [nub, reduced]);
  const text = messages.shell.peek;
  const rows: { icon: LucideIcon; label: string }[] = [{ icon: item.syncing === null ? Hash : RefreshCw,
    label: peekLeadFact(item, text.channels, messages.shell.spaceHeader.syncing) }];
  if (item.unread !== null && item.unread > 0) rows.push({ icon: MessageCircle, label: text.unread(item.unread) });
  if (item.voiceLive === true) rows.push({ icon: Volume2, label: text.voiceHere });
  if (item.owner) rows.push({ icon: ShieldCheck, label: text.owner });
  return (
    <div
      data-scope="space-peek"
      data-part="root"
      data-current={current ? "" : undefined}
      style={{ "--sky-peek-nub": `${nub - PAD}px` } as CSSProperties}
      className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-root"
    >
      <span data-scope="space-peek" data-part="nub" aria-hidden="true"
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-nub"
      />
      <div ref={picture} data-scope="space-peek" data-part="picture" aria-hidden="true"
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-picture"
      >
        <PlaceView place={item.place} w={PICTURE.w} h={PICTURE.h} framing="peek" />
        <span data-scope="space-peek" data-part="shade"
          className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-shade"
        />
      </div>
      <p data-scope="space-peek" data-part="name" data-type="space-title" data-truncate="" data-user-text=""
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-name"
      >
        {item.name}
      </p>
      <ul data-scope="space-peek" data-part="facts"
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-facts"
      >
        {rows.map(({ icon: Icon, label }) => (
          <li key={label} data-scope="space-peek" data-part="fact"
            className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-fact"
          >
            <Icon size={15} aria-hidden="true" />
            <span>{label}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
