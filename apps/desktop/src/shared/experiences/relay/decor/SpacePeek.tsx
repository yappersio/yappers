// Relay's Space peek (design-system 4.6.1 "SpacePeek"): a black card 256
// wide with a 10 px chamfer -- the door's art as a lime duotone whose colour
// scans in when the card opens (a `translateY` window, 240 ms), the Space
// code in condensed 25, the name, and the facts in Fira caps. Real facts
// only: the channel count, the unread total when there is any, voice when
// this device is in it, and ownership. The peek is the whole card: the
// skin takes the hover card's own box away.

import { useLayoutEffect, useRef } from "react";

import { useI18n } from "../../../../i18n/I18nProvider";
import type { SpacePeekProps } from "../../../theme/decorSlots";
import { titleTextLang } from "../../../theme/userTextLang";
import { usePlaceArt } from "../../../ui/art/usePlaceArt";
import { EASE, PEEK_SCAN_MS } from "../portal/curves";

const PEEK_ART_PX = 256;

export function SpacePeek({ item }: SpacePeekProps) {
  const { messages } = useI18n();
  const text = messages.experienceRelay.peek;
  const lang = titleTextLang(item.name);
  const art = usePlaceArt({ place: item.place, kind: "thumb", size: PEEK_ART_PX });
  const url = art.status === "url" ? art.url : null;
  const colour = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const element = colour.current;
    const inner = element?.firstElementChild ?? null;
    if (element === null || inner === null || document.documentElement.dataset.hubMotion === "reduced") return undefined;
    const timing = { duration: PEEK_SCAN_MS, easing: EASE.out, fill: "backwards" as const };
    const outer = element.animate([{ transform: "translateY(-100%)" }, { transform: "none" }], timing);
    const counter = inner.animate([{ transform: "translateY(100%)" }, { transform: "none" }], timing);
    return () => {
      outer.cancel();
      counter.cancel();
    };
  }, []);
  const facts: string[] = [text.channels(item.channelCount)];
  if (item.unread !== null && item.unread > 0) facts.push(text.unread(item.unread));
  if (item.voiceLive === true) facts.push(text.voice);
  if (item.owner) facts.push(text.owner);
  return (
    <div data-scope="space-peek" data-part="root" data-decor-host="relay"
      className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-root"
    >
      <span data-scope="space-peek" data-part="art" aria-hidden="true"
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-art"
      >
        <span data-scope="relay-door" data-part="duo"
          className="hub-has-scope hub-scope-relay-door hub-has-part hub-part-duo"
        >
          <span data-scope="relay-door" data-part="grey"
            className="hub-has-scope hub-scope-relay-door hub-has-part hub-part-grey"
          >
            {url !== null && <img data-scope="relay-door" data-part="image" src={url} alt="" draggable={false}
              className="hub-has-scope hub-scope-relay-door hub-has-part hub-part-image"
            />}
          </span>
        </span>
        <span ref={colour} data-scope="space-peek" data-part="colour"
          className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-colour"
        >
          <span data-scope="space-peek" data-part="colour-inner"
            className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-colour-inner"
          >
            {url !== null && <img data-scope="relay-door" data-part="image" src={url} alt="" draggable={false}
              className="hub-has-scope hub-scope-relay-door hub-has-part hub-part-image"
            />}
          </span>
        </span>
      </span>
      <span data-scope="space-peek" data-part="code" aria-hidden="true" lang={lang}
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-code"
      >
        {item.code}
      </span>
      <p data-scope="space-peek" data-part="name" lang={lang}
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-name"
      >
        {item.name}
      </p>
      <ul data-scope="space-peek" data-part="facts"
        className="hub-has-scope hub-scope-space-peek hub-has-part hub-part-facts"
      >
        {facts.map((fact) => (
          <li key={fact}>{fact}</li>
        ))}
      </ul>
    </div>
  );
}
