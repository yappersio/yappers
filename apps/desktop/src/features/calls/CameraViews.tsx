// A call's camera (`cameraActions.ts`, `cameraHooks.ts`): the Camera key of the call's controls
// (the desktop panel, the phone's call strip), the person's own picture, and a friend's picture in
// place of their tile.

import { SwitchCamera, Video, VideoOff } from "lucide-react";
import { useEffect, useRef, type ReactNode } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";

import { flipCamera, isCameraShare } from "../screenShare/cameraActions";
import { useCamera } from "./cameraHooks";
import { callMediaRuntime } from "./callMediaRuntime";
import { StreamCanvas } from "./StreamStage";
import { useShareState, useWatchState } from "../screenShare/useScreenShare";
import { type WatchController } from "../screenShare/watchController";
import "./CameraViews.css";

/**
 * The Camera toggle of the call's controls; nothing where this device sends no camera or the
 * person may not stream here (unless the camera is on). A phone keeps it in its call strip: its
 * nav drawer panel stays four touch-sized keys.
 */
export function CameraIconButton({ disabled = false, mayStream = true, voicePart }: {
  disabled?: boolean; mayStream?: boolean; voicePart?: "panel-camera";
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const camera = useCamera();
  if (!camera.available || (!mayStream && !camera.on) || (voicePart && isMobileRuntime())) {
    return null;
  }
  return (
    <HubIconButton
      size="md"
      data-voice-part={voicePart}
      label={camera.on ? text.cameraOff : text.cameraOn}
      pressed={camera.on}
      disabled={disabled || camera.busy}
      icon={camera.on ? <Video size={18} /> : <VideoOff size={18} />}
      onClick={() => void (camera.on
        ? callMediaRuntime.cameraOff() : callMediaRuntime.cameraOn())}
    />
  );
}

/** The friend's camera: the picture, a spinner until the first one. Nothing while not watched. */
export function PeerCameraView({ name, controller, fallback }: {
  name: string; controller: WatchController; fallback: ReactNode;
}) {
  const { messages } = useI18n();
  const watch = useWatchState(controller);
  const shown = watch.phase !== "idle" && watch.info?.source === "camera";
  // The sharer sends while a stage shows.
  useEffect(() => (shown ? controller.holdStage() : undefined), [shown, controller]);
  if (!shown) return fallback;
  return (
    <div
      className="hub-camera-peer"
      data-playing={watch.playing ? "" : undefined}
    >
      {watch.phase === "watching" && (
        <StreamCanvas controller={controller} session={watch.session}
          label={messages.screenShare.peerCameraLabel(name)} />
      )}
      {!watch.playing && (
        <span className="hub-camera-peer-wait">
          <HubSpinner size={24} />
        </span>
      )}
    </div>
  );
}

/** The local tile owns only its video element; capture belongs to the call lifetime. */
export function SelfCameraView() {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const share = useShareState();
  const ref = useRef<HTMLVideoElement>(null);
  const stream = isCameraShare(share) ? share.preview : null;
  useEffect(() => {
    const video = ref.current;
    if (video === null) return undefined;
    video.srcObject = stream;
    if (stream !== null) void video.play().catch(() => undefined);
    return () => {
      video.srcObject = null;
    };
  }, [stream]);
  if (stream === null) return null;
  return (
    <div className="hub-camera-self-tile"
      data-mirrored={share.facing === "user" ? "" : undefined}>
      <video
        ref={ref}
        muted
        playsInline
        autoPlay
        disablePictureInPicture
        aria-label={text.selfCameraLabel}
      />
      <HubIconButton
        size="md"
        className="hub-camera-flip"
        label={text.flipCamera}
        disabled={share.changing || share.phase !== "live"}
        icon={<SwitchCamera size={18} />}
        onClick={() => void flipCamera()}
      />
    </div>
  );
}
