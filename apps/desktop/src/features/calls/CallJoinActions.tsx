import { useLayoutEffect, useRef, type ReactNode } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, type HubButtonSize } from "../../shared/ui/primitive/HubButton";
import { useCameraJoin } from "./cameraHooks";
import "./call-media.css";

/**
 * Join and, where this device may send a camera, Join with camera: the pair every call surface
 * offers. Join says "video" while anyone in the call sends one; `children` lead the row (a ring's
 * Decline).
 */
export function CallJoinActions({ video, canStream, voiceLabel, size, busy, disabled, onJoin,
  onCamera, children }: {
  video: boolean; canStream: boolean; voiceLabel?: string; size?: HubButtonSize;
  busy?: boolean; disabled?: boolean; onJoin(): void; onCamera(): void; children?: ReactNode;
}) {
  const text = useI18n().messages.voice, camera = useCameraJoin(canStream);
  return <div className="call-join-actions">
    {children}
    <HubButton variant="primary" size={size} state={Boolean(busy) ? "busy" : "idle"} disabled={disabled} onClick={onJoin}>
      {video ? text.joinVideo : (voiceLabel ?? text.joinVoice)}
    </HubButton>
    {camera && <HubButton size={size} disabled={disabled} onClick={onCamera}>
      {text.joinWithCamera}
    </HubButton>}
  </div>;
}

/** A join takes its focused button away: focus moves to `target`, never to the page. */
export function useFocusAfterJoin(joined: boolean, target: () => HTMLElement | null): void {
  const was = useRef(joined);
  useLayoutEffect(() => {
    if (joined && !was.current && document.activeElement === document.body) target()?.focus();
    was.current = joined;
  }, [joined]);
}
