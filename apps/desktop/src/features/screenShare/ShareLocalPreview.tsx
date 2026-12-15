import { AppWindow, Monitor, Video } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import {
  getNativeSharePreview, PREVIEW_HEIGHT, PREVIEW_WIDTH, type NativePreview,
} from "../../bridge/screenShareBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";
import type { ShareControllerState } from "./shareController";
import { followPreview, previewPixels } from "./previewPixels";

type Source = Omit<NativePreview, "nv12">;
type Surface = ShareControllerState["surface"];

export function ShareSourceCard({ source, surface }: { source?: Source; surface?: Surface }) {
  const text = useI18n().messages.screenShare;
  const kind = source?.surface ?? surface;
  const Icon = kind === "window" ? AppWindow : kind === "device" ? Video : Monitor;
  const title = !kind ? text.sharing : kind === "window" ? source?.title.trim() || text.window
    : kind === "device" ? text.videoDevice
    : source?.number ? text.screenNumber(source.number) : text.screen;
  return (
    <span className="share-source-card">
      <Icon size={28} aria-hidden="true" />
      <HubTooltip label={title}><bdi data-truncate="">{title}</bdi></HubTooltip>
      <span>{text.liveBadge}{source && ` · ${text.sourceSize(source.width, source.height)}`}</span>
    </span>
  );
}

interface PreviewProps {
  stream: MediaStream | null;
  label: string;
  surface?: Surface;
  generation?: string | null;
  native?: ShareControllerState["nativePreview"];
}

function NativePicture({ generation, sample, label, surface }: {
  generation: string; sample: boolean; label: string; surface?: Surface;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [source, setSource] = useState<Source>();
  const [ready, setReady] = useState(false);

  useEffect(() => followPreview(
    () => getNativeSharePreview(generation),
    preview => {
      if (!preview) {
        setReady(false);
        setSource(undefined);
        return;
      }
      const { nv12, ...next } = preview;
      setSource(next);
      const pixels = nv12 && previewPixels(nv12);
      const context = pixels && canvas.current?.getContext("2d");
      if (!context || !pixels) {
        setReady(false);
        return;
      }
      const image = context.createImageData(PREVIEW_WIDTH, PREVIEW_HEIGHT);
      image.data.set(pixels);
      context.putImageData(image, 0, 0);
      setReady(true);
    },
    sample,
  ), [generation, sample]);

  return (
    <>
      {!ready && <ShareSourceCard source={source} surface={surface} />}
      {sample && (
        <canvas ref={canvas} width={PREVIEW_WIDTH} height={PREVIEW_HEIGHT}
          className="share-local-picture" data-empty={ready ? undefined : ""} aria-label={label} />
      )}
    </>
  );
}

/** Web capture already has a track. Keep its card until playback really starts. */
function WebPicture({ stream, label, surface }: PreviewProps & { stream: MediaStream }) {
  const ref = useRef<HTMLVideoElement>(null);
  const [playing, setPlaying] = useState<MediaStream | null>(null);
  useEffect(() => {
    const video = ref.current;
    if (video === null) return;
    const track = stream.getVideoTracks()[0];
    const show = () => {
      if (track && !track.muted && track.readyState === "live" && video.videoWidth > 0) setPlaying(stream);
    };
    const hide = () => setPlaying(null);
    video.srcObject = stream;
    video.addEventListener("playing", show);
    track?.addEventListener("unmute", show);
    track?.addEventListener("mute", hide);
    track?.addEventListener("ended", hide);
    void video.play().catch(() => {
      if (video.srcObject === stream) hide();
    });
    return () => {
      video.removeEventListener("playing", show);
      track?.removeEventListener("unmute", show);
      track?.removeEventListener("mute", hide);
      track?.removeEventListener("ended", hide);
      video.srcObject = null;
    };
  }, [stream]);
  return (
    <>
      {playing !== stream && <ShareSourceCard surface={surface} />}
      <video ref={ref} data-scope="share-preview" data-part="video"
        data-empty={playing === stream ? undefined : ""} onError={() => setPlaying(null)}
        muted playsInline autoPlay disablePictureInPicture aria-label={label}
        className="share-local-picture hub-has-scope hub-scope-share-preview hub-has-part hub-part-video" />
    </>
  );
}

export function ShareLocalPreview({ stream, label, generation, native, surface }: PreviewProps) {
  if (stream) return <WebPicture stream={stream} label={label} surface={surface} />;
  if (native && generation) {
    return <NativePicture key={generation} generation={generation} sample={native === "sample"}
      label={label} surface={surface} />;
  }
  return <ShareSourceCard surface={surface} />;
}
