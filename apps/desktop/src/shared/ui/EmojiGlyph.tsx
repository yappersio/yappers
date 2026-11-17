import { useMemo, useState } from "react";

import { emojiComponentSwatch, emojiGraphicUrl } from "../emoji/emojiGraphics";
import { splitEmojiText } from "../emoji/emojiUnicode";

/** Pinned local artwork. The Unicode remains in flow for text selection, copy and speech. */
export function EmojiGlyph({ char }: { char: string }) {
  const url = emojiGraphicUrl(char);
  // A file that failed once falls back to the Unicode text; a different drawing gets a fresh try.
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const failed = url !== null && failedUrl === url;
  const swatch = emojiComponentSwatch(char);
  return <span data-scope="emoji-glyph" data-part="root"
    data-state={swatch !== null ? "component" : url === null ? "text" : failed ? "failed" : "ready"}
    className="hub-has-scope hub-scope-emoji-glyph hub-has-part hub-part-root"
  >
    <span data-scope="emoji-glyph" data-part="unicode"
      className="hub-has-scope hub-scope-emoji-glyph hub-has-part hub-part-unicode"
    >{char}</span>
    {swatch !== null ? <span data-scope="emoji-glyph" data-part="swatch" aria-hidden="true"
      style={{ backgroundColor: swatch }}
      className="hub-has-scope hub-scope-emoji-glyph hub-has-part hub-part-swatch"
    /> : url !== null && !failed &&
      <img data-scope="emoji-glyph" data-part="art" src={url} alt="" aria-hidden="true"
        draggable={false} loading="lazy" decoding="async" onError={() => setFailedUrl(url)}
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
