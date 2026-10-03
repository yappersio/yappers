import { useEffect, useRef } from "react";

/**
 * The local preview of a share (T13, SS6; `docs/design/screen-share.md`, "What the user gets"): the
 * captured stream itself in a muted `<video>`, never decoded and never sent through the page --
 * what the sharer sees is what the capture delivers. Nothing shows until the stream is there; the
 * element lets go of the stream when it goes, so a stopped capture is not held.
 */
export function ShareLocalPreview({
  stream,
  label,
}: {
  stream: MediaStream | null;
  label: string;
}) {
  const ref = useRef<HTMLVideoElement>(null);

  useEffect(() => {
    const video = ref.current;
    if (video === null) return undefined;
    video.srcObject = stream;
    if (stream !== null) void video.play().catch(() => undefined);
    return () => {
      video.srcObject = null;
    };
  }, [stream]);

  return (
    <video
      ref={ref}
      data-scope="share-preview"
      data-part="video"
      data-empty={stream === null ? "" : undefined}
      muted
      playsInline
      autoPlay
      disablePictureInPicture
      aria-label={label}
      className="hub-has-scope hub-scope-share-preview hub-has-part hub-part-video"
    />
  );
}
