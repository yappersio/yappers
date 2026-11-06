import { Play } from "lucide-react";
import { useId } from "react";

import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";

/** The same reserved poster for providers and bounded direct audio/video links. */
export function LinkPlayerPoster({ title, provider, glyph, thumbnail = null, label, busy = false,
  disabled = false, onPlay,
}: { title: string; provider: string; glyph: string; thumbnail?: string | null;
  label: string; busy?: boolean; disabled?: boolean; onPlay(): void }) {
  const titleId = useId();
  return (
    <button type="button" data-scope="link-embed" data-part="play" aria-label={label}
      aria-describedby={titleId} aria-busy={busy} disabled={disabled || busy} onClick={onPlay}
      className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-play"
    >
      {thumbnail !== null && <img data-scope="link-embed" data-part="poster-image"
        src={thumbnail} alt="" decoding="async" loading="lazy" draggable={false}
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-poster-image"
      />}
      <span data-scope="link-embed" data-part="provider-glyph" aria-hidden="true"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-provider-glyph"
      >{glyph}</span>
      <span data-scope="link-embed" data-part="play-icon" aria-hidden="true"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-play-icon"
      >
        {busy ? <HubSpinner size={24} /> : <Play focusable={false} />}
      </span>
      <span data-scope="link-embed" data-part="poster-copy"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-poster-copy"
      >
        <span id={titleId} data-scope="link-embed" data-part="title" data-type="author" dir="auto"
          className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-title"
        >{title}</span>
        <span data-scope="link-embed" data-part="detail" data-type="caption" dir="auto"
          className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-detail"
        >{provider}</span>
      </span>
    </button>
  );
}
