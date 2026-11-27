import { useEffect, useRef, useState } from "react";

import { scopedChannelMessagesAround } from "../../../bridge/scopedMessagesBridge";
import { anatomyProps } from "../../../shared/ui/anatomy";
import { loadStoredAttachmentImage } from "../../../shared/ui/viewer/attachmentImageLoader";
import { releaseImageUrl } from "../../../shared/ui/viewer/imagePreview";

interface FirstImage {
  originOperationId: string;
  fileName: string;
  mediaType: string;
}

/** The most posts whose first image is remembered; the oldest goes first. */
const MAX_FIRST_IMAGES = 256;
/** What each post's first message holds, read once per post while it has an answer to keep. */
const firstImages = new Map<string, Promise<FirstImage | null>>();

/** Forgets every post's thumbnail: another account's posts are not this one's to answer. */
export function clearForumThumbCache(): void {
  firstImages.clear();
}

/**
 * The first image of a post's first message, which is the post's anchor: the one-message page the
 * reply jump reads, then the first available image attachment of it. A null answer is not kept,
 * so a post whose image was still downloading is read again; the map is a bounded LRU.
 */
function firstImageOf(spaceId: string, channelId: string, anchor: string): Promise<FirstImage | null> {
  const key = `${spaceId}:${channelId}:${anchor}`;
  const remembered = firstImages.get(key);
  if (remembered !== undefined) {
    // Move it to the newest end.
    firstImages.delete(key);
    firstImages.set(key, remembered);
    return remembered;
  }
  const held = scopedChannelMessagesAround(spaceId, channelId, anchor, 2).then((page) => {
    const message = page.messages.find((candidate) => candidate.createOperationId === anchor);
    if (message === undefined || message.content.kind !== "available") return null;
    return (
      message.content.attachments.find(
        (attachment) => attachment.mediaType.startsWith("image/") && attachment.state === "available",
      ) ?? null
    );
  });
  // A failed or empty read is not an answer to remember.
  held.then(
    (image) => { if (image === null) firstImages.delete(key); },
    () => firstImages.delete(key),
  );
  firstImages.set(key, held);
  while (firstImages.size > MAX_FIRST_IMAGES) {
    const oldest = firstImages.keys().next().value;
    if (oldest === undefined) break;
    firstImages.delete(oldest);
  }
  return held;
}

/**
 * A forum post's thumbnail: the first image of its first message, loaded only once the row is
 * near the viewport, through the same stored-thumbnail path the message attachments use. A post
 * without an image draws a zero-size marker and nothing else, so its row keeps its height; the
 * image's URL is released when the row leaves.
 */
export function ScopedForumThumb({
  spaceId,
  channelId,
  anchor,
}: {
  spaceId: string;
  channelId: string;
  anchor: string;
}) {
  const marker = useRef<HTMLSpanElement>(null);
  const [near, setNear] = useState(false);
  const [url, setUrl] = useState<string | null>(null);

  useEffect(() => {
    const element = marker.current;
    if (element === null || typeof IntersectionObserver === "undefined") {
      setNear(true);
      return undefined;
    }
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) {
        setNear(true);
        observer.disconnect();
      }
    }, { rootMargin: "200px" });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    if (!near) return undefined;
    let live = true;
    let made: string | null = null;
    void firstImageOf(spaceId, channelId, anchor)
      .then(async (image) => {
        if (image === null || !live) return;
        const loaded = await loadStoredAttachmentImage(
          image,
          { kind: "spaceChannel", spaceId, channelId, createOperationId: anchor, originOperationId: image.originOperationId },
          () => live,
          true,
        );
        if (loaded === null) return;
        if (!live) {
          releaseImageUrl(loaded);
          return;
        }
        made = loaded;
        setUrl(loaded);
      })
      .catch(() => undefined);
    return () => {
      live = false;
      if (made !== null) releaseImageUrl(made);
    };
  }, [anchor, channelId, near, spaceId]);

  return (
    <span ref={marker} data-loaded={url === null ? undefined : ""} {...anatomyProps("span", { "data-scope": "space-forum", "data-part": "post-thumb" })}>
      {url !== null && <img src={url} alt="" draggable={false} />}
    </span>
  );
}
