import { useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";

import { useI18n } from "../../i18n/I18nProvider";
import { useLayer } from "../../shared/ui/overlay/layerStack";
import { useLayerRoot } from "../../shared/ui/overlay/useLayerRoot";
import { HubAvatar, type HubAvatarProps } from "../../shared/ui/primitive/HubAvatar";
import { usePersonPhoto } from "../../state/photos/personPhotos";
import "./profilePhotoZoom.css";

/** The enlarged photo's side, px, before the window's own limit (`min(80vw, 80vh)`) applies. */
const ZOOM_SIDE = 512;

/**
 * A profile's avatar (test 0.0.1 #144): a real photo is one button that opens it larger, growing
 * out of the avatar; a generated or initials avatar is the plain avatar, with nothing to press.
 */
export function ProfileAvatar({ accountId, name, presence = null, size }: {
  accountId: string;
  name: string;
  presence?: HubAvatarProps["presence"];
  size: HubAvatarProps["size"];
}) {
  const { messages } = useI18n();
  const photo = usePersonPhoto(accountId);
  const trigger = useRef<HTMLButtonElement>(null);
  const [from, setFrom] = useState<DOMRect | null>(null);
  const avatar = <HubAvatar seed={accountId} name={name} presence={presence} size={size} standalone={false} />;
  if (photo === null) return avatar;
  return (
    <>
      <button ref={trigger} type="button" className="profile-photo-trigger"
        aria-label={messages.people.zoomPhoto}
        onClick={() => setFrom(trigger.current?.getBoundingClientRect() ?? null)}>
        {avatar}
      </button>
      {from !== null && (
        <PhotoZoom src={photo} label={name} from={from} opener={trigger.current}
          onClosed={() => setFrom(null)} />
      )}
    </>
  );
}

/**
 * The enlarged photo over a dimmed page: it grows from the avatar's place (FLIP, transform and
 * opacity alone, one layer) and shrinks back into it. Escape, a click or a tap anywhere closes
 * it; focus goes back to the avatar.
 */
function PhotoZoom({ src, label, from, opener, onClosed }: {
  src: string; label: string; from: DOMRect; opener: HTMLElement | null; onClosed(): void;
}) {
  // The enlarged photo covers the whole window, so it sits above any popover or card it was
  // opened from (the profile card is itself a floating popover).
  const root = useLayerRoot("modal");
  const overlay = useRef<HTMLDivElement>(null);
  const [phase, setPhase] = useState<"from" | "open" | "closing">("from");
  const close = () => setPhase((current) => (current === "closing" ? current : "closing"));
  useLayer(true, {
    kind: "popover",
    modal: false,
    closing: phase === "closing",
    element: () => overlay.current,
    onDismiss: close,
    opener,
    returnFocus: true,
  });
  useLayoutEffect(() => {
    overlay.current?.focus({ preventScroll: true });
    const frame = requestAnimationFrame(() => setPhase("open"));
    return () => cancelAnimationFrame(frame);
  }, []);
  const reduced = typeof matchMedia !== "undefined"
    && (matchMedia("(prefers-reduced-motion: reduce)").matches
      || document.documentElement.dataset.hubMotion === "reduced");
  useLayoutEffect(() => {
    if (phase === "closing" && reduced) onClosed();
  }, [phase, reduced, onClosed]);

  const side = Math.min(ZOOM_SIDE, window.innerWidth * 0.8, window.innerHeight * 0.8);
  const left = (window.innerWidth - side) / 2;
  const top = (window.innerHeight - side) / 2;
  const at = phase === "open" ? "none"
    : `translate(${from.left - left}px, ${from.top - top}px) scale(${from.width / side})`;
  const style = { left, top, inlineSize: side, blockSize: side, transform: at } as CSSProperties;
  if (root === null) return null;
  return createPortal(
    <div ref={overlay} className="profile-photo-zoom" data-phase={phase} role="dialog"
      aria-label={label} tabIndex={-1} onClick={close}
      onTransitionEnd={(event) => {
        if (phase === "closing" && event.target === event.currentTarget.lastElementChild) onClosed();
      }}>
      <span className="profile-photo-zoom-backdrop" aria-hidden="true" />
      <img className="profile-photo-zoom-image" src={src} alt="" draggable={false} style={style} />
    </div>,
    root,
  );
}
