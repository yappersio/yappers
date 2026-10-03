// The square crop stage (test round 1, T9): the picture on a canvas under a shape guide, which the
// reader drags to place, and zooms with the wheel, the slider or the plus and minus keys. The
// window itself (`CropWindow`, in source pixels) lives in a ref the owner reads when it applies;
// dragging and the wheel draw the canvas once per animation frame and re-render nothing, and only
// the zoom the slider shows is state. The guide takes the look's avatar shape (`--hub-radius-avatar`:
// round, or square in Pixel City and Relay), so the reader sees what the avatar will show.

import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
  type RefObject,
} from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { HubSlider } from "../primitive/HubSlider";
import {
  MAX_ZOOM,
  MIN_ZOOM,
  ZOOM_STEP,
  centeredWindow,
  clampZoom,
  panWindow,
  zoomOf,
  zoomWindow,
  type CropWindow,
} from "./cropModel";
import { drawCrop } from "./photoCanvas";
import type { PhotoSource } from "./photoSource";

/** The stage's side in CSS pixels (the stylesheet sets the same). */
export const STAGE_SIDE = 280;
/** Pixels an arrow key moves the picture; Shift moves it further. */
const KEY_PAN = 12;
const KEY_PAN_FAR = 48;
/** The zoom a wheel notch multiplies by. */
const WHEEL_ZOOM = 1.12;

export function PhotoCropper({ source, cropRef }: { source: PhotoSource; cropRef: RefObject<CropWindow | null> }) {
  const { messages } = useI18n();
  const text = messages.photos;
  const stageRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const frameRef = useRef<number | null>(null);
  const dragRef = useRef<{ pointerId: number; x: number; y: number } | null>(null);
  const [zoom, setZoom] = useState(MIN_ZOOM);

  const requestDraw = useCallback(() => {
    if (frameRef.current !== null) return;
    frameRef.current = requestAnimationFrame(() => {
      frameRef.current = null;
      const canvas = canvasRef.current;
      const crop = cropRef.current;
      if (canvas !== null && crop !== null) drawCrop(canvas, source.bitmap, crop);
    });
  }, [cropRef, source]);

  // A new picture starts centred, on the whole short side.
  useLayoutEffect(() => {
    cropRef.current = centeredWindow(source.size);
    setZoom(MIN_ZOOM);
    const canvas = canvasRef.current;
    if (canvas !== null) {
      const scale = Math.max(1, window.devicePixelRatio || 1);
      canvas.width = Math.round(STAGE_SIDE * scale);
      canvas.height = Math.round(STAGE_SIDE * scale);
    }
    requestDraw();
    return () => {
      if (frameRef.current !== null) cancelAnimationFrame(frameRef.current);
      frameRef.current = null;
    };
  }, [source, cropRef, requestDraw]);

  /** Applies a zoom about (`anchorX`, `anchorY`), fractions of the stage. */
  function zoomTo(next: number, anchorX = 0.5, anchorY = 0.5) {
    const crop = cropRef.current;
    if (crop === null) return;
    const clamped = clampZoom(next);
    cropRef.current = zoomWindow(source.size, crop, clamped, anchorX, anchorY);
    setZoom(clamped);
    requestDraw();
  }

  function panBy(dx: number, dy: number) {
    const crop = cropRef.current;
    const stage = stageRef.current;
    if (crop === null || stage === null) return;
    cropRef.current = panWindow(source.size, crop, dx, dy, stage.clientWidth || STAGE_SIDE);
    requestDraw();
  }

  // The wheel needs a listener that may cancel the page's own scroll, which React's is not.
  const zoomRef = useRef(zoomTo);
  zoomRef.current = zoomTo;
  useEffect(() => {
    const stage = stageRef.current;
    if (stage === null) return undefined;
    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      const rect = stage.getBoundingClientRect();
      const crop = cropRef.current;
      if (crop === null) return;
      const factor = event.deltaY < 0 ? WHEEL_ZOOM : 1 / WHEEL_ZOOM;
      zoomRef.current(
        zoomOf(source.size, crop) * factor,
        (event.clientX - rect.left) / Math.max(1, rect.width),
        (event.clientY - rect.top) / Math.max(1, rect.height),
      );
    };
    stage.addEventListener("wheel", onWheel, { passive: false });
    return () => stage.removeEventListener("wheel", onWheel);
  }, [cropRef, source]);

  function onPointerDown(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0 || dragRef.current !== null) return;
    dragRef.current = { pointerId: event.pointerId, x: event.clientX, y: event.clientY };
    event.currentTarget.setPointerCapture(event.pointerId);
    event.currentTarget.dataset.dragging = "";
  }

  function onPointerMove(event: PointerEvent<HTMLDivElement>) {
    const drag = dragRef.current;
    if (drag === null || drag.pointerId !== event.pointerId) return;
    panBy(event.clientX - drag.x, event.clientY - drag.y);
    drag.x = event.clientX;
    drag.y = event.clientY;
  }

  function endDrag(event: PointerEvent<HTMLDivElement>) {
    if (dragRef.current?.pointerId !== event.pointerId) return;
    dragRef.current = null;
    delete event.currentTarget.dataset.dragging;
  }

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const step = event.shiftKey ? KEY_PAN_FAR : KEY_PAN;
    switch (event.key) {
      case "ArrowLeft":
        panBy(step, 0);
        break;
      case "ArrowRight":
        panBy(-step, 0);
        break;
      case "ArrowUp":
        panBy(0, step);
        break;
      case "ArrowDown":
        panBy(0, -step);
        break;
      case "+":
      case "=":
        zoomTo(zoom + ZOOM_STEP);
        break;
      case "-":
      case "_":
        zoomTo(zoom - ZOOM_STEP);
        break;
      case "0":
        cropRef.current = centeredWindow(source.size);
        zoomTo(MIN_ZOOM);
        break;
      default:
        return;
    }
    event.preventDefault();
  }

  return (
    <div data-scope="photo-crop" data-part="cropper"
      className="hub-has-scope hub-scope-photo-crop hub-has-part hub-part-cropper"
    >
      <div
        ref={stageRef}
        data-scope="photo-crop"
        data-part="stage"
        role="group"
        tabIndex={0}
        aria-label={text.cropStageLabel}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onKeyDown={onKeyDown}
        className="hub-has-scope hub-scope-photo-crop hub-has-part hub-part-stage"
      >
        <canvas ref={canvasRef} data-scope="photo-crop" data-part="canvas" aria-hidden="true"
          className="hub-has-scope hub-scope-photo-crop hub-has-part hub-part-canvas"
        />
        <span data-scope="photo-crop" data-part="guide" aria-hidden="true"
          className="hub-has-scope hub-scope-photo-crop hub-has-part hub-part-guide"
        />
      </div>
      <HubSlider
        label={text.zoom}
        value={zoom}
        min={MIN_ZOOM}
        max={MAX_ZOOM}
        step={0.01}
        format={text.zoomValue}
        onValueChange={(next) => zoomTo(next)}
      />
    </div>
  );
}
