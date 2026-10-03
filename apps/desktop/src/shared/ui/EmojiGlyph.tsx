import { useId, useMemo } from "react";

import { emojiComponentSwatch, useEmojiGraphic } from "../emoji/emojiGraphics";
import { splitEmojiText } from "../emoji/emojiUnicode";

/** Each inline SVG owns its local definition ids; repeated flags must not share another drawing's clip. */
export function namespaceEmojiSvg(body: string, prefix: string): string {
  const safePrefix = prefix.replace(/[^A-Za-z0-9_-]/gu, "");
  const ids = new Map<string, string>();
  for (const match of body.matchAll(/\bid=(["'])([^"']+)\1/gu)) ids.set(match[2], `${safePrefix}-${match[2]}`);
  return body.replace(/\bid=(["'])([^"']+)\1/gu, (_all, quote: string, id: string) =>
    `id=${quote}${ids.get(id) ?? id}${quote}`)
    .replace(/url\((["']?)#([^\s)"']+)\1\)/gu, (_all, quote: string, id: string) =>
      `url(${quote}#${ids.get(id) ?? id}${quote})`)
    .replace(/\b(href|xlink:href)=(["'])#([^"']+)\2/gu, (_all, attribute: string, quote: string, id: string) =>
      `${attribute}=${quote}#${ids.get(id) ?? id}${quote}`);
}

/** Pinned local artwork. The Unicode remains in flow for text selection, copy and speech. */
export function EmojiGlyph({ char }: { char: string }) {
  const { phase, graphic } = useEmojiGraphic(char);
  const id = useId();
  const body = useMemo(() => graphic === null ? null : namespaceEmojiSvg(graphic.body, `emoji-${id}`), [graphic, id]);
  const swatch = emojiComponentSwatch(char);
  return <span data-scope="emoji-glyph" data-part="root"
    data-state={swatch !== null ? "component" : graphic !== null ? "ready" : phase === "ready" ? "text" : phase}
    className="hub-has-scope hub-scope-emoji-glyph hub-has-part hub-part-root"
  >
    <span data-scope="emoji-glyph" data-part="unicode"
      className="hub-has-scope hub-scope-emoji-glyph hub-has-part hub-part-unicode"
    >{char}</span>
    {swatch !== null ? <span data-scope="emoji-glyph" data-part="swatch" aria-hidden="true"
      style={{ backgroundColor: swatch }}
      className="hub-has-scope hub-scope-emoji-glyph hub-has-part hub-part-swatch"
    /> : graphic !== null &&
      <svg data-scope="emoji-glyph" data-part="art" aria-hidden="true" focusable="false"
        viewBox={`0 0 ${graphic.width} ${graphic.height}`}
        // This body comes only from the pinned Twemoji package, never a message or uploaded SVG.
        dangerouslySetInnerHTML={{ __html: body ?? "" }}
        className="hub-has-scope hub-scope-emoji-glyph hub-has-part hub-part-art"
      />}
  </span>;
}

/** Only ordinary message text is decorated; callers keep code and links as their original text. */
export function EmojiText({ text }: { text: string }) {
  const parts = useMemo(() => splitEmojiText(text), [text]);
  return <>{parts.map((part, index) => part.kind === "emoji"
    ? <EmojiGlyph key={index} char={part.value} /> : part.value)}</>;
}
