// A call's camera (`cameraActions.ts`, `cameraHooks.ts`): the Camera key of the call's controls
// (the desktop panel, the phone's call strip), and the picture a participant's card shows as its
// face while their camera is on, with this device's own controls over its own picture.

import { Mic, MicOff, SwitchCamera, Video, VideoOff } from "lucide-react";
import { useEffect, useRef } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";

import { flipCamera, isCameraShare } from "../screenShare/cameraActions";
import { shareController } from "../screenShare/shareController";
import { useCamera } from "./cameraHooks";
import { createKeptElement } from "./keptElement";
import type { CameraWatch } from "./callMediaModel";
import { callMediaRuntime } from "./callMediaRuntime";
import { StreamCanvas } from "./StreamStage";
import { useShareState, useWatchState } from "../screenShare/useScreenShare";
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

/**
 * A friend's camera as their card's face: the picture, a spinner until the first one, and in
 * words why it cannot show (the sharer is full, or the watch failed).
 */
export function PeerCameraPicture({ name, camera }: { name: string; camera: CameraWatch }) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const watch = useWatchState(camera.controller);
  const shown = watch.phase !== "idle" && watch.info?.source === "camera";
  // The sharer sends while a picture shows.
  useEffect(() => (shown ? camera.controller.holdStage() : undefined), [shown, camera.controller]);
  if (camera.reason !== null) {
    return <span className="hub-camera-status" data-type="caption">
      {camera.reason === "full" ? text.cameraFull : text.cameraUnavailable}
    </span>;
  }
  return <span className="hub-camera-peer" data-playing={watch.playing ? "" : undefined}>
    {shown && watch.phase === "watching" && (
      <StreamCanvas controller={camera.controller} session={watch.session}
        label={text.peerCameraLabel(name)} />
    )}
    {!watch.playing && <span className="hub-camera-wait"><HubSpinner size={24} /></span>}
  </span>;
}

/**
 * This device's camera picture: one video element per capture stream, kept while that stream is
 * the live camera's and released (its stream let go) the moment it is not.
 */
const selfVideos = createKeptElement((stream: MediaStream) => {
  const video = document.createElement("video");
  video.className = "hub-camera-self";
  video.muted = true;
  video.playsInline = true;
  video.autoplay = true;
  video.disablePictureInPicture = true;
  video.srcObject = stream;
  return video;
}, (video) => {
  video.srcObject = null;
  video.remove();
});
shareController.subscribe(() => {
  const share = shareController.getState();
  selfVideos.keepOnly(isCameraShare(share) ? share.preview : null);
});

/**
 * This device's camera as its own card's face: the one video element of the local picture,
 * mirrored while it faces the person. The element lives as long as the capture stream, so the
 * card enlarged, gone full screen and back shows the same element, never a new one. Capture
 * belongs to the call's lifetime, not to this view.
 */
export function SelfCameraPicture() {
  const { messages } = useI18n();
  const share = useShareState();
  const host = useRef<HTMLSpanElement>(null);
  const stream = isCameraShare(share) ? share.preview : null;
  const mirrored = share.facing === "user";
  const label = messages.screenShare.selfCameraLabel;
  useEffect(() => {
    const slot = host.current;
    if (slot === null || stream === null) return undefined;
    const video = selfVideos.take(stream);
    video.setAttribute("aria-label", label);
    video.toggleAttribute("data-mirrored", mirrored);
    slot.append(video);
    void video.play().catch(() => undefined);
    return () => {
      if (video.parentElement === slot) video.remove();
    };
  }, [stream, mirrored, label]);
  return <span ref={host} className="hub-camera-self-host" />;
}

/**
 * The controls over this device's own picture, centred at its foot: flip the camera, turn it off,
 * mute. They show on hover and keyboard focus, and always on touch.
 */
export function SelfCameraControls({ muted, muteDisabled, onMute }: {
  muted: boolean; muteDisabled: boolean; onMute(): void;
}) {
  const { messages } = useI18n();
  const text = messages.screenShare;
  const share = useShareState();
  const camera = useCamera();
  return <>
    <HubIconButton size="md" label={text.flipCamera}
      disabled={share.changing || share.phase !== "live"}
      icon={<SwitchCamera size={18} />} onClick={() => void flipCamera()} />
    <HubIconButton size="md" label={text.cameraOff} disabled={camera.busy}
      icon={<VideoOff size={18} />} onClick={() => void callMediaRuntime.cameraOff()} />
    <HubIconButton size="md" label={messages.voice.mute} pressed={muted}
      disabled={muteDisabled} icon={muted ? <MicOff size={18} /> : <Mic size={18} />}
      onClick={onMute} />
  </>;
}
