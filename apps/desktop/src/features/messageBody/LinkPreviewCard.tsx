// The preview a message's sender embedded for one of its links (the Signal model: the sender built
// it through the mailbox servers, so drawing it fetches nothing). Every string is sender content
// and is drawn as React text, never as markup. The whole card is one press target (an overlay
// button, so the picture stays inert): pressing it only asks `onOpenLink`, which goes through the
// app's external-link confirmation; nothing opens on its own. The card reads as a chat app's link
// embed: the picture at its ratio with a play button for a video site, then the site, the title
// (two lines) and the description (two lines). A preview without a picture is a compact text card.
import type { ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { LinkPreview } from "../../bridge/scopedMessageDto";
import { Play } from "lucide-react";

/** Video sites: their picture is a poster with a play button, at 16:9. */
function isVideoHost(host: string): boolean {
  return host === "youtu.be" || /(^|\.)(youtube|vimeo|twitch|dailymotion)\.(com|tv)$/u.test(host);
}

/** The address's host without a leading `www.`, or the address itself when it does not parse. */
function hostOf(url: string): string {
  try {
    return new URL(url).hostname.replace(/^www\./u, "");
  } catch {
    return url;
  }
}

export interface LinkPreviewCardProps {
  preview: LinkPreview;
  /** The preview's picture (one of the message's own files), drawn above the card's text. */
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
  const video = isVideoHost(host);
  return (
    <div data-scope="link-embed" data-part="root" data-kind="link" data-player-card="" data-card="preview"
      data-media={thumbnailNode !== null ? (video ? "video" : "image") : undefined}
      data-state="card" className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-root"
    >
      {thumbnailNode !== null && (
        <span data-scope="link-embed" data-part="media"
          className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-media"
        >
          <span data-scope="link-embed" data-part="thumbnail" inert
            className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-thumbnail"
          >{thumbnailNode}</span>
          {video && (
            <span data-scope="link-embed" data-part="play-icon" aria-hidden="true"
              className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-play-icon"
            ><Play focusable={false} /></span>
          )}
        </span>
      )}
      <span data-scope="link-embed" data-part="poster-copy"
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-poster-copy"
      >
        <span data-scope="link-embed" data-part="detail" data-type="caption" dir="auto"
          className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-detail"
        >{detail}</span>
        <span data-scope="link-embed" data-part="title" data-type="author" dir="auto"
          className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-title"
        >{title}</span>
        {preview.description !== undefined && <span data-scope="link-embed"
          data-part="description" data-type="caption" dir="auto"
          className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-description"
        >{preview.description}</span>}
      </span>
      <button type="button" data-scope="link-embed" data-part="open"
        aria-label={text.openLink(title)} onClick={() => onOpenLink(preview.url)}
        className="hub-has-scope hub-scope-link-embed hub-has-part hub-part-open"
      />
    </div>
  );
}
