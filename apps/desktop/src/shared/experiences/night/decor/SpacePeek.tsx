// Night Transit Space peek (design-system 4.2.1 SpacePeek; the mockup's
// `.peek`): a window onto the station's place (the banner framing of the
// full place with its beacons, under a shade), revealed by a circle growing
// from the top centre (the mockup's `circle(0 -> 150%)`, as a round clip
// scaled up over its counter-scaled content), a travel hint, then the line
// badge with the Space's two-character code, its name in condensed type and
// one line of facts the stores really hold (channels, unread, voice here).
// The card's surface is the hover card's, skinned.

import { useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { ArrowRight } from "lucide-react";
import { useStore } from "zustand";

import { useI18n } from "../../../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../../theme/applyAppearance";
import type { SpacePeekProps } from "../../../theme/decorSlots";
import { userTextLang } from "../../../theme/userTextLang";
import { lineColor } from "../palettes";
import { peekRevealAnimations } from "../portal/layers";
import { lineCode } from "./SpaceHeader";
import { NightPlace } from "./WorldBackdrop";

export function SpacePeek({ item }: SpacePeekProps) {
  const { messages } = useI18n();
  const text = messages.shell.peek;
  const root = useRef<HTMLDivElement>(null);
  const lens = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const reduced = useStore(appliedAppearanceStore, (state) => state.effective.motion === "reduced");
  // The card may stay mounted while hidden (not yet placed, its anchor out of view): the reveal
  // plays only while it shows, and the place's beacons run once it has opened (inside the
  // growing clip they would start invisible and leave the compositor).
  const [shown, setShown] = useState(false);
  const [open, setOpen] = useState(false);
  useLayoutEffect(() => {
    const element = root.current;
    if (element === null) return undefined;
    const check = () => setShown(element.checkVisibility({ visibilityProperty: true }));
    check();
    const positioner = element.closest('[data-part="positioner"]');
    if (positioner === null) return undefined;
    const observer = new MutationObserver(check);
    observer.observe(positioner, { attributes: true, attributeFilter: ["data-positioned", "data-anchor-hidden"] });
    return () => observer.disconnect();
  }, []);
  useLayoutEffect(() => {
    setOpen(false);
    if (!shown || lens.current === null || content.current === null) return undefined;
    if (reduced) {
      setOpen(true);
      return undefined;
    }
    const animations = peekRevealAnimations(lens.current, content.current);
    let current = true;
    void Promise.all(animations.map((animation) => animation.finished)).then(
      () => {
        if (current) setOpen(true);
      },
      () => undefined,
    );
    return () => {
      current = false;
      animations.forEach((animation) => animation.cancel());
    };
  }, [reduced, shown]);
  const facts: string[] = [text.channels(item.channelCount)];
  if (item.unread !== null && item.unread > 0) facts.push(text.unread(item.unread));
  if (item.voiceLive === true) facts.push(text.voiceHere);
  const lang = userTextLang(item.name);
  return (
    <div
      ref={root}
      data-scope="night-peek"
      data-part="root"
      style={{ "--night-line": lineColor(item.spaceId, item.place) } as CSSProperties}
      className="hub-has-scope hub-scope-night-peek hub-has-part hub-part-root"
    >
      <div data-scope="night-peek" data-part="view" aria-hidden="true"
        className="hub-has-scope hub-scope-night-peek hub-has-part hub-part-view"
      >
        <div ref={lens} data-scope="night-peek" data-part="lens"
          className="hub-has-scope hub-scope-night-peek hub-has-part hub-part-lens"
        >
          <div ref={content} data-scope="night-peek" data-part="lens-content"
            className="hub-has-scope hub-scope-night-peek hub-has-part hub-part-lens-content"
          >
            <NightPlace place={item.place} use="banner" live={shown && open} />
          </div>
        </div>
        <span data-scope="night-peek" data-part="hint"
          className="hub-has-scope hub-scope-night-peek hub-has-part hub-part-hint"
        >
          <ArrowRight size={12} />
          {messages.experienceNight.peek.travel}
        </span>
      </div>
      <div data-scope="night-peek" data-part="meta"
        className="hub-has-scope hub-scope-night-peek hub-has-part hub-part-meta"
      >
        <span
          data-scope="night-peek"
          data-part="badge"
          aria-hidden="true"
          lang={lang}
          className="hub-has-scope hub-scope-night-peek hub-has-part hub-part-badge"
        >
          {lineCode(item.spaceId, item.name)}
        </span>
        <div data-scope="night-peek" data-part="text"
          className="hub-has-scope hub-scope-night-peek hub-has-part hub-part-text"
        >
          <p data-scope="night-peek" data-part="name" lang={lang}
            className="hub-has-scope hub-scope-night-peek hub-has-part hub-part-name"
          >
            {item.name}
          </p>
          <p data-scope="night-peek" data-part="facts"
            className="hub-has-scope hub-scope-night-peek hub-has-part hub-part-facts"
          >
            {facts.join(" · ")}
          </p>
        </div>
      </div>
    </div>
  );
}
