// The poster a video's sender made (`hub_core::video_poster`): a small JPEG that is one more
// attachment of the same message, named by the message's `videoPosters` pairs. The pairs are read
// here by index, the poster's file leaves the message's files, and the video's tile draws the
// poster before the video itself is downloaded, ahead of the frame drawn from a local copy.

import { useEffect, useState } from "react";

import type { VideoPosterPair } from "../../../bridge/scopedMessageDto";
import { useCurrentSession } from "../../../state/session/currentSession";
import { canAutomaticallyDownloadPhoto } from "../../files/autoDownloadPolicy";
import { permitsAutomaticDownload } from "../../files/localDownloadChoices";
import type { AttachmentFetchPurpose, ExpectedAttachmentMetadata } from "../../files/attachmentSafety";
import { releaseImageUrl } from "./imagePreview";
import type { VideoPoster } from "./videoPoster";

/** What a video's tile needs of its poster file to show it. */
export interface PosterFileRef {
  /** Stable identity of the poster file within the account. */
  identity: string;
  automaticDownloadId: string;
  available: boolean;
  /** The file may be fetched on its own. */
  downloadable: boolean;
  expected: ExpectedAttachmentMetadata;
  download(purpose: AttachmentFetchPurpose, expected: ExpectedAttachmentMetadata): Promise<boolean>;
  thumbnail(live: () => boolean, reducedMotion: boolean): Promise<string | null>;
}

/** Which attachments of a message are posters and which video each belongs to. */
export interface PosterPairs {
  /** The index of the poster of the video at `videoIndex`, when it has one. */
  posterOf(videoIndex: number): number | undefined;
  /** Whether the attachment at `index` is a poster, hidden from the files. */
  isPoster(index: number): boolean;
}

const NO_POSTERS: PosterPairs = { posterOf: () => undefined, isPoster: () => false };

/**
 * The pairs of a message with `count` attachments. A pair that names an attachment the message
 * does not have, or one already named, is ignored (the host sends only checked pairs; this is
 * the second line).
 */
export function posterPairs(pairs: readonly VideoPosterPair[] | undefined, count: number): PosterPairs {
  if (pairs === undefined || pairs.length === 0) return NO_POSTERS;
  const posters = new Map<number, number>();
  const used = new Set<number>();
  for (const { video, poster } of pairs) {
    if (video >= count || poster >= count || used.has(video) || used.has(poster) || video === poster) continue;
    used.add(video);
    used.add(poster);
    posters.set(video, poster);
  }
  const hidden = new Set(posters.values());
  return { posterOf: (video) => posters.get(video), isPoster: (index) => hidden.has(index) };
}

/**
 * The URL of a poster file's picture: from the file when it is here, else after the fetch a small
 * image gets like any other (`mayFetch`, the photo policy's answer); null when it cannot be had.
 * The caller owns the URL and releases it.
 */
export async function senderPosterUrl(file: PosterFileRef, mayFetch: boolean, live: () => boolean): Promise<string | null> {
  if (!file.available) {
    if (!file.downloadable || !mayFetch) return null;
    if (!await file.download("automatic", file.expected) || !live()) return null;
  }
  return file.thumbnail(live, false);
}

/**
 * The sender's poster drawn on a video's tile: the poster file's picture, once it is here or the
 * photo policy lets it be fetched like any small image. Null until then, and whenever the video
 * has none; the tile then keeps its other ways to a poster.
 */
export function useSenderPoster(file: PosterFileRef | undefined, enabled: boolean, trustedSender: boolean): VideoPoster | null {
  const session = useCurrentSession();
  const [poster, setPoster] = useState<VideoPoster | null>(null);
  const identity = file?.identity;
  const available = file?.available === true;
  useEffect(() => {
    if (file === undefined || !enabled) return undefined;
    let live = true;
    let held: string | null = null;
    const mayFetch = canAutomaticallyDownloadPhoto(trustedSender) && permitsAutomaticDownload(session, file.automaticDownloadId);
    void senderPosterUrl(file, mayFetch, () => live).then((url) => {
      if (!live) {
        releaseImageUrl(url);
        return;
      }
      held = url;
      if (url !== null) setPoster({ url, width: 0, height: 0, duration: null });
    }, () => undefined);
    return () => {
      live = false;
      releaseImageUrl(held);
      setPoster(null);
    };
    // The poster follows the file's identity and presence, not every render of its ref.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [identity, available, enabled, trustedSender]);
  return poster;
}
