// The image view: the picture fitted in a fixed stage, wheel zoom about the
// pointer, drag to pan, double-click between fit and 100 %, and a small toolbar
// (zoom out, the level, zoom in, fit, 100 %). The geometry (`imageViewModel`)
// lives in refs and reaches the picture as one `transform` written straight
// to the element, so a wheel tick or a drag commits no React state and moves
// only a compositor layer; React re-renders only when the fit state flips.

import { Scan, ZoomIn, ZoomOut } from "lucide-react";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type PointerEvent,
} from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { promoteForGesture } from "../motion/promote";
import { HubButton, HubIconButton } from "../primitive/HubButton";
import { HubSpinner } from "../primitive/HubSpinner";
import {
  ZOOM_STEP,
  clampView,
  fittedView,
  isFitted,
  panBy,
  wheelFactor,
  zoomAt,
  type ImageView as View,
  type Point,
  type Size,
} from "./imageViewModel";
import { useFocusWhenIdle } from "./useFocusWhenIdle";
import { useAppearance } from "../../theme/useAppearance";

export interface ImageViewProps {
  url: string;
  fileName: string;
  /** The picture could not be decoded (a format this webview lacks). */
  onFailed(): void;
  stopOnHide?: boolean;
  /** Only a fitted image can dismiss its mobile viewer by a downward swipe. */
  onDismiss?(): void;
}

/** A keyboard pan moves the picture this far. */
const KEY_PAN_PX = 48;

interface Geometry {
  stage: Size;
  image: Size | null;
  view: View | null;
  fitted: boolean;
}

export function ImageView({ url, fileName, onFailed, stopOnHide = false, onDismiss }: ImageViewProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.viewer.image;
  const stageRef = useRef<HTMLDivElement | null>(null);
  const imageRef = useRef<HTMLImageElement | null>(null);
  const levelRef = useRef<HTMLOutputElement | null>(null);
  const geometry = useRef<Geometry>({
    stage: { width: 0, height: 0 },
    image: null,
    view: null,
    fitted: true,
  });
  const pointers = useRef(new Map<number, Point>());
  const gesture = useRef<{ start: Point; previous: Point; time: number; distance: number; pinched: boolean; canDismiss: boolean; release: () => void } | null>(null);
  const { reduced } = useAppearance();
  const [loaded, setLoaded] = useState(false);
  const [fitted, setFitted] = useState(true);
  const percent = useMemo(() => new Intl.NumberFormat(localeTag, { style: "percent" }), [localeTag]);
  useLayoutEffect(() => {
    if (stopOnHide) imageRef.current?.setAttribute("src", url);
    return () => { if (stopOnHide) imageRef.current?.removeAttribute("src"); };
  }, [stopOnHide, url]);
  useFocusWhenIdle(stageRef);
  useEffect(() => () => {
    gesture.current?.release();
    gesture.current = null;
    const stage = stageRef.current;
    for (const id of pointers.current.keys()) if (stage?.hasPointerCapture(id)) stage.releasePointerCapture(id);
    pointers.current.clear();
  }, []);

  const show = useCallback(
    (view: View) => {
      const state = geometry.current;
      state.view = view;
      const fit = state.image !== null && isFitted(view, state.stage, state.image);
      if (fit !== state.fitted) {
        state.fitted = fit;
        setFitted(fit);
      }
      if (imageRef.current !== null) {
        imageRef.current.style.transform = `translate(${view.x}px, ${view.y}px) scale(${view.scale})`;
      }
      if (levelRef.current !== null) levelRef.current.textContent = percent.format(view.scale);
    },
    [percent],
  );

  /** Runs `change` on the view with the stage and image sizes; nothing before the picture loads. */
  const update = useCallback(
    (change: (view: View, stage: Size, image: Size) => View) => {
      const { view, stage, image } = geometry.current;
      if (view !== null && image !== null) show(change(view, stage, image));
    },
    [show],
  );

  const zoomBy = useCallback(
    (factor: number, anchor?: Point) => {
      update((view, stage, image) => {
        const at = anchor ?? { x: stage.width / 2, y: stage.height / 2 };
        return zoomAt(view, view.scale * factor, at, stage, image);
      });
    },
    [update],
  );

  const fit = useCallback(() => update((_view, stage, image) => fittedView(stage, image)), [update]);
  const actualSize = useCallback(
    () =>
      update((view, stage, image) =>
        zoomAt(view, 1, { x: stage.width / 2, y: stage.height / 2 }, stage, image),
      ),
    [update],
  );

  useEffect(() => {
    const stage = stageRef.current;
    if (stage === null) return undefined;
    const observer = new ResizeObserver(([entry]) => {
      if (!entry) return;
      const { width, height } = entry.contentRect;
      geometry.current.stage = { width, height };
      const { view, stage: size, image, fitted: wasFitted } = geometry.current;
      if (image === null || !width || !height) return;
      show(view === null || wasFitted ? fittedView(size, image) : clampView(view, size, image));
      if (view === null) setLoaded(true);
    });
    observer.observe(stage);
    const onWheel = (event: WheelEvent) => {
      const { view, image, stage: size } = geometry.current;
      if (view === null || image === null) return;
      event.preventDefault();
      const box = stage.getBoundingClientRect();
      const anchor = { x: event.clientX - box.left, y: event.clientY - box.top };
      zoomBy(wheelFactor(event, size.height), anchor);
    };
    stage.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      observer.disconnect();
      stage.removeEventListener("wheel", onWheel);
    };
  }, [show, zoomBy]);

  function handleLoad() {
    const element = imageRef.current;
    if (element === null) return;
    geometry.current.image = { width: element.naturalWidth, height: element.naturalHeight };
    geometry.current.fitted = true;
    // A cached image may load before the first layout. Let the observer
    // fit it then instead of forcing layout during the dialog's entrance.
    if (!geometry.current.stage.width || !geometry.current.stage.height) return;
    show(fittedView(geometry.current.stage, geometry.current.image));
    setLoaded(true);
  }

  function handlePointerDown(event: PointerEvent<HTMLDivElement>) {
    const element = imageRef.current;
    if (event.button !== 0 || element === null || !loaded || pointers.current.size >= 2) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture(event.pointerId);
    event.currentTarget.setAttribute("data-dragging", "");
    event.currentTarget.removeAttribute("data-settling");
    const point = { x: event.clientX, y: event.clientY };
    pointers.current.set(event.pointerId, point);
    if (gesture.current === null) {
      gesture.current = { start: point, previous: point, time: performance.now(), distance: 0, pinched: false,
        canDismiss: onDismiss !== undefined && event.pointerType !== "mouse" && geometry.current.fitted,
        release: promoteForGesture(element) };
    } else {
      gesture.current.pinched = true;
      gesture.current.canDismiss = false;
      gesture.current.distance = 0;
      event.currentTarget.style.removeProperty("transform");
      event.currentTarget.style.removeProperty("opacity");
    }
  }

  function handlePointerMove(event: PointerEvent<HTMLDivElement>) {
    const current = gesture.current;
    if (current === null || !pointers.current.has(event.pointerId)) return;
    const before = Array.from(pointers.current.values());
    const point = { x: event.clientX, y: event.clientY };
    pointers.current.set(event.pointerId, point);
    const after = Array.from(pointers.current.values());
    if (after.length === 2 && before.length === 2) {
      const oldA = before[0]!, oldB = before[1]!, a = after[0]!, b = after[1]!;
      const oldDistance = Math.hypot(oldA.x - oldB.x, oldA.y - oldB.y);
      const nextDistance = Math.hypot(a.x - b.x, a.y - b.y);
      if (oldDistance < 1) return;
      const box = event.currentTarget.getBoundingClientRect();
      const oldCenter = { x: (oldA.x + oldB.x) / 2 - box.left, y: (oldA.y + oldB.y) / 2 - box.top };
      const delta = { x: (a.x + b.x - oldA.x - oldB.x) / 2, y: (a.y + b.y - oldA.y - oldB.y) / 2 };
      update((view, stage, image) => panBy(zoomAt(view, view.scale * nextDistance / oldDistance, oldCenter, stage, image), delta, stage, image));
    } else {
      const delta = { x: point.x - current.previous.x, y: point.y - current.previous.y };
      const total = { x: point.x - current.start.x, y: point.y - current.start.y };
      if (!geometry.current.fitted) current.canDismiss = false;
      current.distance = current.canDismiss ? Math.max(0, total.y) : 0;
      if (current.canDismiss && Math.abs(total.x) > 12 && Math.abs(total.x) > Math.abs(total.y)) current.canDismiss = false;
      if (current.canDismiss && total.y > 0) {
        current.distance = total.y;
        event.currentTarget.style.transform = `translate3d(0,${total.y}px,0)`;
        event.currentTarget.style.opacity = `${Math.max(0.35, 1 - total.y / Math.max(1, geometry.current.stage.height))}`;
      } else {
        event.currentTarget.style.removeProperty("transform");
        event.currentTarget.style.removeProperty("opacity");
        update((view, stage, image) => panBy(view, delta, stage, image));
      }
    }
    current.previous = point;
  }

  function endDrag(event: PointerEvent<HTMLDivElement>) {
    const current = gesture.current;
    if (current === null || !pointers.current.has(event.pointerId)) return;
    pointers.current.delete(event.pointerId);
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    const remaining = pointers.current.values().next().value;
    if (remaining !== undefined) { current.previous = remaining; current.start = remaining; return; }
    gesture.current = null;
    current.release();
    event.currentTarget.removeAttribute("data-dragging");
    const duration = Math.max(1, performance.now() - current.time);
    const dismiss = event.type === "pointerup" && current.canDismiss && !current.pinched &&
      (current.distance > Math.min(120, geometry.current.stage.height * 0.22) || (current.distance > 48 && current.distance / duration > 0.6));
    if (!reduced.motion) event.currentTarget.setAttribute("data-settling", "");
    event.currentTarget.style.removeProperty("transform");
    event.currentTarget.style.removeProperty("opacity");
    if (dismiss) onDismiss?.();
  }

  function handleDoubleClick(event: MouseEvent<HTMLDivElement>) {
    if (!geometry.current.fitted) {
      fit();
      return;
    }
    const box = event.currentTarget.getBoundingClientRect();
    update((view, stage, image) =>
      zoomAt(view, 1, { x: event.clientX - box.left, y: event.clientY - box.top }, stage, image),
    );
  }

  function handleKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.target !== event.currentTarget || event.ctrlKey || event.metaKey || event.altKey) return;
    const step = event.shiftKey ? KEY_PAN_PX * 3 : KEY_PAN_PX;
    const pan = (x: number, y: number) =>
      update((view, stage, image) => panBy(view, { x, y }, stage, image));
    switch (event.key) {
      case "+":
      case "=":
        zoomBy(ZOOM_STEP);
        break;
      case "-":
      case "_":
        zoomBy(1 / ZOOM_STEP);
        break;
      case "0":
        fit();
        break;
      case "1":
        actualSize();
        break;
      case "ArrowLeft":
        pan(step, 0);
        break;
      case "ArrowRight":
        pan(-step, 0);
        break;
      case "ArrowUp":
        pan(0, step);
        break;
      case "ArrowDown":
        pan(0, -step);
        break;
      default:
        return;
    }
    event.preventDefault();
  }

  return (
    <div data-scope="viewer-image" data-part="root" data-state={loaded ? "ready" : "loading"}
      className="hub-has-scope hub-scope-viewer-image hub-has-part hub-part-root"
    >
      <div
        ref={stageRef}
        data-scope="viewer-image"
        data-part="stage"
        role="group"
        aria-label={text.label(fileName)}
        tabIndex={0}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={endDrag}
        onPointerCancel={endDrag}
        onLostPointerCapture={endDrag}
        onDoubleClick={handleDoubleClick}
        onKeyDown={handleKeyDown}
        className="hub-has-scope hub-scope-viewer-image hub-has-part hub-part-stage"
      >
        <img
          ref={imageRef}
          data-scope="viewer-image"
          data-part="image"
          src={url}
          alt={fileName}
          draggable={false}
          decoding="async"
          onLoad={handleLoad}
          onError={onFailed}
          className="hub-has-scope hub-scope-viewer-image hub-has-part hub-part-image"
        />
        {!loaded && (
          <span data-scope="viewer-image" data-part="spinner"
            className="hub-has-scope hub-scope-viewer-image hub-has-part hub-part-spinner"
          >
            <HubSpinner size={32} label={messages.viewer.opening} />
          </span>
        )}
      </div>
      <div data-scope="viewer-image" data-part="toolbar" role="group" aria-label={text.toolbar}
        className="hub-has-scope hub-scope-viewer-image hub-has-part hub-part-toolbar"
      >
        <HubIconButton
          label={text.zoomOut}
          size="sm"
          disabled={!loaded}
          icon={<ZoomOut aria-hidden="true" />}
          onClick={() => zoomBy(1 / ZOOM_STEP)}
        />
        <output
          ref={levelRef}
          data-scope="viewer-image"
          data-part="level"
          data-type="meta"
          data-numeric=""
          aria-label={text.zoomLevel(percent.format(1))}
          className="hub-has-scope hub-scope-viewer-image hub-has-part hub-part-level"
        >
          {percent.format(1)}
        </output>
        <HubIconButton
          label={text.zoomIn}
          size="sm"
          disabled={!loaded}
          icon={<ZoomIn aria-hidden="true" />}
          onClick={() => zoomBy(ZOOM_STEP)}
        />
        <HubIconButton
          label={text.fit}
          size="sm"
          pressed={fitted}
          disabled={!loaded}
          icon={<Scan aria-hidden="true" />}
          onClick={fit}
        />
        <HubButton
          variant="ghost"
          size="xs"
          disabled={!loaded}
          aria-label={`${text.actualSize} (1:1)`}
          onClick={actualSize}
        >
          1:1
        </HubButton>
      </div>
    </div>
  );
}
