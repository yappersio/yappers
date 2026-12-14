import { useEffect, useRef, useState } from "react";
import { attachmentMetadataKey, type AttachmentSafety } from "../../files/attachmentSafety";
import { gifImage } from "./imagePreview";

import {
  loadPreview,
  revokePreview,
  type PreviewContent,
  type PreviewFailure,
  type ViewerSource,
} from "./previewContent";

export type PreviewState =
  | { status: "loading" }
  | { status: "failed"; failure: PreviewFailure; safety?: AttachmentSafety }
  | { status: "ready"; content: PreviewContent; safety?: AttachmentSafety };

/**
 * A media view's object URL is freed this long after the viewer closes, so
 * the picture does not blank while the window plays its exit.
 */
const REVOKE_DELAY_MS = 400;

/**
 * Loads the preview while the viewer is open (and again after `attempt`
 * changes: Retry). The result of a load the viewer has since closed or
 * retried is dropped, and its object URL freed; the open view's URL is freed
 * when the viewer closes.
 */
export function useAttachmentPreview(
  source: ViewerSource,
  open: boolean,
  attempt: number,
  reducedMotion = false,
): PreviewState {
  const [state, setState] = useState<PreviewState>({ status: "loading" });
  const sourceRef = useRef(source);
  sourceRef.current = source;

  // A new opening or a retry starts from "loading" in the same render, so the
  // previous result (whose object URL may be freed by now) is never painted.
  const identity = `${source.actionTarget?.key ?? "attachment"}:${attachmentMetadataKey(source)}`;
  const detectedGif = useRef<string | null>(null);
  const motion = useRef({ identity, value: reducedMotion, revision: 0 });
  if (motion.current.identity !== identity) {
    motion.current = { identity, value: reducedMotion, revision: 0 };
    detectedGif.current = null;
  } else if (motion.current.value !== reducedMotion) {
    motion.current.value = reducedMotion;
    if (gifImage(source) || detectedGif.current === identity) motion.current.revision += 1;
  }
  const motionRevision = motion.current.revision;
  const [seen, setSeen] = useState({ open, attempt, identity, motionRevision });
  if (seen.open !== open || seen.attempt !== attempt || seen.identity !== identity || seen.motionRevision !== motionRevision) {
    setSeen({ open, attempt, identity, motionRevision });
    if (open) setState({ status: "loading" });
  }

  useEffect(() => {
    if (!open) return undefined;
    let current = true;
    let held: PreviewContent | null = null;
    // Ref/effect replay and a synchronous dismissal can invalidate the
    // opening in this same commit. Avoid a duplicate bridge read and Blob.
    const requested = sourceRef.current;
    queueMicrotask(() => {
      if (!current) return;
      void loadPreview(requested, {
        reducedMotion: () => motion.current.value,
        onGif: () => { if (current) detectedGif.current = identity; },
        live: () => current,
      }).then((result) => {
        if (!result.ok) {
          if (current) setState({ status: "failed", failure: result.failure, ...(result.safety === undefined ? {} : { safety: result.safety }) });
          return;
        }
        if (!current) {
          revokePreview(result.content);
          return;
        }
        held = result.content;
        setState({ status: "ready", content: result.content, ...(result.safety === undefined ? {} : { safety: result.safety }) });
      });
    });
    return () => {
      current = false;
      const content = held;
      if (content !== null && content.kind === "image" && content.gif === true) {
        setState({ status: "loading" });
      }
      if (content !== null) window.setTimeout(() => revokePreview(content), REVOKE_DELAY_MS);
    };
  }, [open, attempt, identity, motionRevision]);

  return state;
}
