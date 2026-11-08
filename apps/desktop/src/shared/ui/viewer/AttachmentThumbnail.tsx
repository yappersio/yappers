import { useEffect, useRef, useState, type ReactNode } from "react";

import { inlineAttachmentKind } from "./inlineAttachmentPreview";
import { useVisibleAttachment } from "./useVisibleAttachment";
import { releaseImageUrl } from "./imagePreview";
import { previewRetryDelay } from "./previewRetry";
import { attachmentMetadataKey } from "../../files/attachmentSafety";

/** The glyph's existing box is also the picture's box; an unsupported or failed image keeps its glyph. */
export function AttachmentThumbnail({ identity: sourceIdentity, fileName, mediaType, sizeBytes, enabled = true, available = true, load, children }: {
  identity: string;
  fileName: string;
  mediaType: string;
  sizeBytes: number;
  enabled?: boolean;
  /** Stored media availability; a fresh manual Download can recover a failed request. */
  available?: boolean;
  /** Already bounded by the native decoder; never raw sender-controlled source bytes. */
  load(live: () => boolean): Promise<string | null>;
  children: ReactNode;
}) {
  const identity = `${sourceIdentity}:${attachmentMetadataKey({ fileName, mediaType, sizeBytes })}`;
  const root = useRef<HTMLSpanElement>(null);
  const observed = useRef(false);
  const visible = useVisibleAttachment(root, observed, identity);
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [retryTick, setRetryTick] = useState(0);
  const retry = useRef({ key: "", index: 0 });
  const retryKey = `${identity}:${available ? 1 : 0}`;
  if (retry.current.key !== retryKey) retry.current = { key: retryKey, index: 0 };
  const loadRef = useRef(load);
  loadRef.current = load;
  const eligible = inlineAttachmentKind({ fileName, mediaType, sizeBytes }) === "image";
  const attempt = useRef({ identity, started: false, terminal: false, result: null as Promise<string | null> | null });
  const lastAvailable = useRef(available);
  const availabilityLost = useRef(false);
  const [seen, setSeen] = useState(identity);
  if (seen !== identity) {
    setSeen(identity);
    setUrl(null);
    setFailed(false);
    attempt.current = { identity, started: false, terminal: false, result: null };
    lastAvailable.current = available;
    availabilityLost.current = false;
  } else if (lastAvailable.current !== available) {
    lastAvailable.current = available;
    availabilityLost.current = !available;
    setUrl(null);
    if (available && !failed && !attempt.current.terminal) {
      attempt.current = { identity, started: false, terminal: false, result: null };
    }
  }
  useEffect(() => {
    if (!visible || !observed.current || !enabled || !eligible || (availabilityLost.current && !available)) return undefined;
    let live = true;
    let settled = false;
    let held: string | null = null;
    let retryTimer = 0;
    const mine = attempt.current;
    const scheduleRetry = () => {
      const delay = previewRetryDelay(retry.current.index);
      if (delay === null) return false;
      retry.current.index += 1;
      retryTimer = window.setTimeout(() => {
        if (live) setRetryTick((tick) => tick + 1);
      }, delay);
      return true;
    };
    if (!attempt.current.started) {
      attempt.current.started = true;
      attempt.current.result = loadRef.current(() => live).catch(() => null);
    }
    void attempt.current.result?.then((result) => {
      if (!live) {
        releaseImageUrl(result);
        return;
      }
      if (result === null && !mine.terminal && eligible && available && scheduleRetry()) {
        attempt.current = { identity, started: false, terminal: false, result: null };
        return;
      }
      settled = true;
      held = result;
      if (result !== null) retry.current.index = 0;
      setUrl(result);
      if (result === null) {
        mine.terminal = true;
        setFailed(true);
      }
    });
    return () => {
      live = false;
      window.clearTimeout(retryTimer);
      releaseImageUrl(held);
      if (held?.startsWith("blob:")) setUrl(null);
      if ((!settled || held?.startsWith("blob:")) && attempt.current === mine && !mine.terminal) {
        attempt.current = { identity, started: false, terminal: false, result: null };
      }
    };
  }, [visible, enabled, eligible, identity, available, retryTick]);
  return (
    <span ref={root} data-scope="attachment-thumbnail" data-part="root" aria-hidden="true"
      className="hub-has-scope hub-scope-attachment-thumbnail hub-has-part hub-part-root"
    >
      {url !== null && !failed && visible && observed.current ? <img src={url} alt="" decoding="async" onError={() => {
        attempt.current.terminal = true; releaseImageUrl(url); setUrl(null); setFailed(true);
      }} /> : children}
    </span>
  );
}
