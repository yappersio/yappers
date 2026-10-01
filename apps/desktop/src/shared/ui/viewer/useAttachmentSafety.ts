import { useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { attachmentMetadataKey, type AttachmentSafety } from "../../files/attachmentSafety";
import { attachmentAccountIsCurrent, readAttachmentSafety, type AttachmentActionTarget } from "./attachmentActions";
import { PREVIEW_MAX_BYTES, type ViewerSource } from "./previewContent";

/** Bound to the mounted owner and its exact account/message/attachment, not an array index. */
export function useAttachmentActionTarget(accountId: string, identity: string): AttachmentActionTarget {
  const latest = useRef({ identity, alive: true });
  latest.current.identity = identity;
  useEffect(() => { latest.current.alive = true; return () => { latest.current.alive = false; }; }, []);
  return useMemo(() => ({ key: identity, isCurrent: () => latest.current.alive && latest.current.identity === identity && attachmentAccountIsCurrent(accountId) }), [accountId, identity]);
}

/** Inspection never fetches a file; a completed download triggers a bounded native read. */
export function useAttachmentSafety(source: ViewerSource, available: boolean, root?: RefObject<HTMLElement | null>): AttachmentSafety | null {
  const key = `${source.actionTarget?.key ?? "attachment"}:${attachmentMetadataKey(source)}`;
  const latest = useRef(source);
  latest.current = source;
  const [held, setHeld] = useState<{ key: string; safety: AttachmentSafety | null } | null>(null);
  useEffect(() => {
    if (!available || latest.current.sizeBytes > PREVIEW_MAX_BYTES || latest.current.inspectSafety === undefined) { if (!available) latest.current.invalidateSafety?.(); setHeld(null); return undefined; }
    let current = true;
    let started = false;
    const inspect = () => {
      if (!current || started || latest.current.sizeBytes > PREVIEW_MAX_BYTES || latest.current.actionTarget?.isCurrent() === false) return;
      started = true;
      void readAttachmentSafety(latest.current).then((safety) => {
        if (current && latest.current.actionTarget?.isCurrent() !== false) setHeld({ key, safety });
      });
    };
    let observer: IntersectionObserver | null = null;
    const element = root?.current;
    if (element !== undefined && element !== null && typeof IntersectionObserver !== "undefined") {
      observer = new IntersectionObserver(([entry]) => { if (entry?.isIntersecting) { observer?.disconnect(); inspect(); } });
      observer.observe(element);
    } else inspect();
    return () => { current = false; observer?.disconnect(); };
  }, [key, available, root]);
  return held?.key === key && available ? held.safety : null;
}
