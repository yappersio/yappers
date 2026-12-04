import { Play } from "lucide-react";
import { useId, type ReactNode } from "react";

import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";

/**
 * The reserved poster of a provider card. `thumbnailNode` is the sender-embedded preview's
 * picture, drawn behind the play button (a sibling of it, so no control nests in another).
 */
export function LinkPlayerPoster({ title, provider, glyph, thumbnailNode = null, label, busy = false,
  disabled = false, onPlay,
}: { title: string; provider: string; glyph: string; thumbnailNode?: ReactNode;
  label: string; busy?: boolean; disabled?: boolean; onPlay(): void }) {
  const titleId = useId();
  return (
    <>
      {thumbnailNode !== null && <span data-scope="link-embed" data-part="thumbnail" inert
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-thumbnail"
      >{thumbnailNode}</span>}
      <button type="button" data-scope="link-embed" data-part="play" aria-label={label}
        aria-describedby={titleId} aria-busy={busy} disabled={disabled || busy} onClick={onPlay}
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-play"
      >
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
    </>
  );
}
