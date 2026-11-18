/** The ways a camera's frames reach the encode worker (M5, MD-13). */
export type CameraFramePath = "worker" | "page" | "video";

/**
 * Where a camera's frames are read: in the worker when its own `MediaStreamTrackProcessor` is
 * there (WebKit's path), else the page's processor, else the video-callback fallback.
 */
export function selectCameraFramePath(facts: {
  workerTrackProcessor: boolean;
  pageTrackProcessor: boolean;
}): CameraFramePath {
  if (facts.workerTrackProcessor) return "worker";
  return facts.pageTrackProcessor ? "page" : "video";
}

/** WebKit camera frames without a main-thread MediaStreamTrackProcessor. No frame queue:
 * a video callback produces one frame only for a pending read, at the camera's own rate. */
export function hasVideoFrameSource(): boolean {
  return typeof VideoFrame !== "undefined" && typeof HTMLVideoElement !== "undefined" &&
    typeof HTMLVideoElement.prototype.requestVideoFrameCallback === "function";
}

export function cameraFrames(track: MediaStreamTrack): ReadableStream<VideoFrame> {
  const video = document.createElement("video");
  video.muted = true;
  video.playsInline = true;
  video.setAttribute("aria-hidden", "true");
  video.tabIndex = -1;
  // WebKit needs a connected video, but this media source is not a second preview.
  video.style.cssText = "position:fixed;width:1px;height:1px;opacity:0;pointer-events:none;";
  video.srcObject = new MediaStream([track]);
  const canvas = document.createElement("canvas");
  const context = canvas.getContext("2d", { alpha: false });
  let callback: number | null = null;
  let stopped = false;
  let deadline: ReturnType<typeof setTimeout> | undefined;
  let ended: () => void;
  const cleanup = () => {
    stopped = true;
    if (callback !== null) video.cancelVideoFrameCallback(callback);
    callback = null;
    clearTimeout(deadline);
    track.removeEventListener("ended", ended);
    video.pause(); video.srcObject = null; video.remove();
    canvas.width = 0; canvas.height = 0;
  };
  return new ReadableStream<VideoFrame>({
    start(controller) {
      ended = () => { if (!stopped) { controller.close(); cleanup(); } };
      track.addEventListener("ended", ended, { once: true });
      if (track.readyState === "ended") { ended(); return; }
      document.body.append(video);
      void video.play().catch((error) => {
        if (!stopped) { controller.error(error); cleanup(); }
      });
    },
    pull(controller) {
      if (stopped || callback !== null) return;
      const frame: VideoFrameRequestCallback = (now) => {
        callback = null;
        if (stopped) return;
        clearTimeout(deadline);
        try {
          if (context === null) throw new Error("Camera pixel surface unavailable");
          // Bake the video's presented orientation into pixels. Raw camera frames can
          // carry rotation separately, which the encoded-frame transport does not carry.
          if (canvas.width !== video.videoWidth) canvas.width = video.videoWidth;
          if (canvas.height !== video.videoHeight) canvas.height = video.videoHeight;
          context.drawImage(video, 0, 0, canvas.width, canvas.height);
          // WebKit can report mediaTime=0 for every live camera frame. Use the
          // callback's monotonic clock so the encoder does not drop them as duplicates.
          controller.enqueue(new VideoFrame(canvas, { timestamp: Math.round(now * 1_000) }));
        } catch (error) { controller.error(error); cleanup(); }
      };
      callback = video.requestVideoFrameCallback(frame);
      deadline = setTimeout(() => {
        if (!stopped) { controller.error(new Error("Camera did not deliver a frame")); cleanup(); }
      }, 5_000);
    },
    cancel() { cleanup(); },
  }, { highWaterMark: 0 });
}
