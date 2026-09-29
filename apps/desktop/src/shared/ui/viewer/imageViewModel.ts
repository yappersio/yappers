// The image view's zoom and pan (pure numbers, no DOM). The image sits at its
// natural size with its top-left corner at (x, y) in the stage's pixels and
// is drawn scaled by `scale` from that corner, so one `translate` and one
// `scale` (compositor-only) place it. A view is always clamped: an image
// smaller than the stage on an axis is centred on it, a larger one cannot
// leave a gap at either edge.

export interface Size {
  width: number;
  height: number;
}

export interface Point {
  x: number;
  y: number;
}

export interface ImageView {
  scale: number;
  x: number;
  y: number;
}

/** The largest zoom, as a multiple of the image's natural size. */
export const MAX_SCALE = 16;
/** One zoom button press. */
export const ZOOM_STEP = 1.25;
/** Wheel sensitivity per pixel of `deltaY`; a pinch (ctrl + wheel) sends smaller deltas. */
const WHEEL_RATE = 0.0015;
const PINCH_RATE = 0.01;
const LINE_HEIGHT_PX = 16;

/** The scale that shows the whole image in the stage, never enlarging it past its natural size. */
export function fitScale(stage: Size, image: Size): number {
  if (image.width <= 0 || image.height <= 0 || stage.width <= 0 || stage.height <= 0) return 1;
  return Math.min(1, stage.width / image.width, stage.height / image.height);
}

function clampScale(scale: number, stage: Size, image: Size): number {
  return Math.min(MAX_SCALE, Math.max(fitScale(stage, image), scale));
}

function clampAxis(offset: number, stage: number, shown: number): number {
  if (shown <= stage) return (stage - shown) / 2;
  return Math.min(0, Math.max(stage - shown, offset));
}

/** `view` moved back inside the stage. */
export function clampView(view: ImageView, stage: Size, image: Size): ImageView {
  return {
    scale: view.scale,
    x: clampAxis(view.x, stage.width, image.width * view.scale),
    y: clampAxis(view.y, stage.height, image.height * view.scale),
  };
}

/** The image at `scale`, centred in the stage. */
function centeredView(scale: number, stage: Size, image: Size): ImageView {
  return clampView({ scale, x: 0, y: 0 }, stage, image);
}

/** The whole image in the stage. */
export function fittedView(stage: Size, image: Size): ImageView {
  return centeredView(fitScale(stage, image), stage, image);
}

/** Zooms to `scale` (between fit and the maximum), the image point under `anchor` staying put. */
export function zoomAt(
  view: ImageView,
  scale: number,
  anchor: Point,
  stage: Size,
  image: Size,
): ImageView {
  const next = clampScale(scale, stage, image);
  const ratio = next / view.scale;
  return clampView(
    {
      scale: next,
      x: anchor.x - (anchor.x - view.x) * ratio,
      y: anchor.y - (anchor.y - view.y) * ratio,
    },
    stage,
    image,
  );
}

/** Moves the image by a drag, keeping it inside the stage. */
export function panBy(view: ImageView, delta: Point, stage: Size, image: Size): ImageView {
  return clampView({ scale: view.scale, x: view.x + delta.x, y: view.y + delta.y }, stage, image);
}

/** The multiplier one wheel event asks for (below 1 zooms out, above 1 zooms in). */
export function wheelFactor(
  event: { deltaY: number; deltaMode: number; ctrlKey: boolean },
  stageHeight: number,
): number {
  const unit = event.deltaMode === 1 ? LINE_HEIGHT_PX : event.deltaMode === 2 ? stageHeight : 1;
  return Math.exp(-event.deltaY * unit * (event.ctrlKey ? PINCH_RATE : WHEEL_RATE));
}

/** Whether the view shows the whole image (the fit view, as far as rounding goes). */
export function isFitted(view: ImageView, stage: Size, image: Size): boolean {
  return Math.abs(view.scale - fitScale(stage, image)) < 1e-6;
}

/** The zoom as the whole percentage the toolbar shows. */
export function zoomPercent(scale: number): number {
  return Math.round(scale * 100);
}
