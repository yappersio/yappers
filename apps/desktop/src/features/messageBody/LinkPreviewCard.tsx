// The preview a message's sender embedded for one of its links (the Signal model: the sender built
// it through the mailbox servers, so drawing it fetches nothing). Every string is sender content
// and is drawn as React text, never as markup. Pressing the card, or its Open in browser button,
// only asks `onOpenLink`, which goes through the app's external-link confirmation; nothing opens
// on its own.
import type { ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { LinkPreview } from "../../bridge/scopedMessageDto";
import { HubButton } from "../../shared/ui/primitive/HubButton";

/** The address's host without a leading `www.`, or the address itself when it does not parse. */
function hostOf(url: string): string {
  try {
    return new URL(url).hostname.replace(/^www\./u, "");
  } catch {
    return url;
  }
}

/**
 * A message's file that is a link preview's picture (named and typed as the host makes it) while
 * the message carries no preview: the host dropped the preview (an edit removed the link), so the
 * picture is orphaned preview-only content and is not listed as a file.
 */
export function isOrphanPreviewThumbnail(
  file: { fileName: string; mediaType: string },
  preview: LinkPreview | undefined,
): boolean {
  return preview === undefined && file.fileName === "link-preview.jpg" && file.mediaType === "image/jpeg";
}

export interface LinkPreviewCardProps {
  preview: LinkPreview;
  /** The preview's picture (one of the message's own files), drawn behind the card's text. */
  thumbnailNode?: ReactNode;
  onOpenLink(url: string): void;
}

export function LinkPreviewCard({ preview, thumbnailNode = null, onOpenLink }: LinkPreviewCardProps) {
  const { messages } = useI18n();
  const text = messages.messageBody.embed;
  const host = hostOf(preview.url);
  // The host always comes from the address itself: a sender's site name can only sit beside it,
  // never stand in for it.
  const detail = preview.siteName === undefined ? host : `${preview.siteName} \u00b7 ${host}`;
  const title = preview.title ?? host;
  const open = () => onOpenLink(preview.url);
  return (
    <div data-scope="link-embed" data-part="root" data-kind="link" data-player-card=""
      data-state="card" className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-root"
    >
      <div data-scope="link-embed" data-part="frame"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-frame"
      >
        {thumbnailNode !== null && <span data-scope="link-embed" data-part="thumbnail" inert
          className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-thumbnail"
        >{thumbnailNode}</span>}
        <button type="button" data-scope="link-embed" data-part="play"
          aria-label={text.openLink(title)} onClick={open}
          className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-play"
        >
          <span data-scope="link-embed" data-part="provider-glyph" aria-hidden="true"
            className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-provider-glyph"
          >{Array.from(host).slice(0, 2).join("").toUpperCase()}</span>
          <span data-scope="link-embed" data-part="poster-copy"
            className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-poster-copy"
          >
            <span data-scope="link-embed" data-part="title" data-type="author" dir="auto"
              className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-title"
            >{title}</span>
            {preview.description !== undefined && <span data-scope="link-embed"
              data-part="description" data-type="caption" dir="auto"
              className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-description"
            >{preview.description}</span>}
            <span data-scope="link-embed" data-part="detail" data-type="caption" dir="auto"
              className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-detail"
            >{detail}</span>
          </span>
        </button>
      </div>
      <span data-scope="link-embed" data-part="side"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-side"
      >
        <HubButton type="button" variant="link" size="xs" onClick={open}>
          {text.openInBrowser}
        </HubButton>
      </span>
    </div>
  );
}
