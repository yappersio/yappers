import type { WorkspaceRect } from "../model/types";

export function workspaceMotionReduced(): boolean {
  return document.documentElement.dataset.hubMotion === "reduced" || matchMedia("(prefers-reduced-motion: reduce)").matches;
}

export interface WorkspaceRectMotionSettings { radius: string; duration: number; easing: string }
export function readWorkspaceRectMotionSettings(element: HTMLElement, duration = 250): WorkspaceRectMotionSettings {
  const style = getComputedStyle(element);
  return {
    radius: style.borderRadius || "0px",
    duration: Number.parseFloat(style.getPropertyValue("--hub-motion-utility")) || duration,
    easing: style.getPropertyValue("--hub-ease-standard").trim() || "cubic-bezier(.22,1,.36,1)",
  };
}

export interface RectMotionPlan { width: number; height: number; from: { transform: string; clipPath: string }; to: { transform: string; clipPath: string } }
export function rectMotionPlan(from: WorkspaceRect, to: WorkspaceRect, radius: string, material: boolean): RectMotionPlan {
  if (!material) {
    const clipPath = `inset(0 round ${radius})`;
    return {
      width: to.width, height: to.height,
      from: { transform: `translate(${from.x}px, ${from.y}px) scale(${from.width / to.width}, ${from.height / to.height})`, clipPath },
      to: { transform: `translate(${to.x}px, ${to.y}px) scale(1, 1)`, clipPath },
    };
  }
  const width = Math.max(from.width, to.width);
  const height = Math.max(from.height, to.height);
  const frame = (rect: WorkspaceRect) => ({
    transform: `translate(${rect.x}px, ${rect.y}px)`,
    clipPath: `inset(0 ${Math.max(0, width - rect.width)}px ${Math.max(0, height - rect.height)}px 0 round ${radius})`,
  });
  return { width, height, from: frame(from), to: frame(to) };
}

/**
 * The settled geometry each frame layer last received from this module, and the layers that run a
 * morph it started. A live gesture skips a layer whose rectangle did not change, and only asks a
 * morphing layer for its animations: `getAnimations()` flushes style, once per call.
 */
const painted = new WeakMap<HTMLElement, string>();
const morphing = new WeakSet<HTMLElement>();
const paintKey = (rect: WorkspaceRect, followPosition: boolean) => `${followPosition ? "follow" : "place"}:${rect.x}:${rect.y}:${rect.width}:${rect.height}`;

/**
 * The pane's edges on whole device pixels, so two neighbours never paint a
 * fractional stroke and the Relay cuts stay crisp at 125%/150%.
 */
export function snapWorkspaceRect(
  rect: WorkspaceRect,
  dpr = typeof window === "undefined" ? 1 : window.devicePixelRatio || 1,
): WorkspaceRect {
  const ratio = Number.isFinite(dpr) && dpr > 0 ? dpr : 1;
  const snap = (value: number) => Math.round(value * ratio) / ratio;
  const x = snap(rect.x), y = snap(rect.y);
  return {
    x,
    y,
    width: Math.max(0, snap(rect.x + rect.width) - x),
    height: Math.max(0, snap(rect.y + rect.height) - y),
  };
}

/** How far a live resize may move a window's frame before its content lays out again. */
export const LIVE_CONTENT_STEP = 48;
/**
 * The width a window's content lays out at while a live resize moves its frame to `frame`, given
 * the width it holds now (at pickup, the window's own). It holds while the frame is at most one
 * step narrower, so the frame clips the overhang instead of showing a gap, then takes the next
 * step up from the frame; the timeline's height cache buckets by the same step, so its rows
 * re-measure once per step instead of once per frame.
 */
export function heldContentWidth(held: number, frame: number): number {
  if (frame <= held && held - frame <= LIVE_CONTENT_STEP) return held;
  return Math.max(LIVE_CONTENT_STEP, Math.ceil(frame / LIVE_CONTENT_STEP) * LIVE_CONTENT_STEP);
}

/**
 * A pointer moves the independent translation without cancelling the pickup size morph. Returns
 * whether anything was written: a layer that already shows `rect` is left alone.
 */
export function paintWorkspaceRect(element: HTMLElement, rect: WorkspaceRect, followPosition: boolean): boolean {
  const target = snapWorkspaceRect(rect);
  const key = paintKey(target, followPosition);
  if (painted.get(element) === key && !morphing.has(element)) return false;
  if (followPosition) {
    element.style.translate = `${target.x}px ${target.y}px`;
    if (morphing.has(element) && element.getAnimations().some(animation => animation.playState === "running" || animation.playState === "paused" || animation.pending)) {
      painted.delete(element);
      return true;
    }
    morphing.delete(element);
    element.style.transform = "";
  } else {
    if (morphing.has(element)) element.getAnimations().forEach(animation => { animation.onfinish = null; animation.cancel(); });
    morphing.delete(element);
    element.style.translate = "";
    element.style.transform = `translate(${target.x}px, ${target.y}px)`;
  }
  element.style.width = `${target.width}px`;
  element.style.height = `${target.height}px`;
  element.style.clipPath = "";
  painted.set(element, key);
  return true;
}

/** Glass never scales or fades: its own sampling layer moves in a clipped envelope. */
export function animateWorkspaceRect(element: HTMLElement, previous: WorkspaceRect | null, rect: WorkspaceRect, material: boolean, duration: number, followPosition: boolean, settings: WorkspaceRectMotionSettings): () => void {
  const target = snapWorkspaceRect(rect);
  element.style.translate = followPosition ? `${target.x}px ${target.y}px` : "";
  const commit = () => {
    element.style.width = `${target.width}px`;
    element.style.height = `${target.height}px`;
    element.style.transform = followPosition ? "" : `translate(${target.x}px, ${target.y}px)`;
    element.style.clipPath = "";
    painted.set(element, paintKey(target, followPosition));
  };
  commit();
  // Direct manipulation may move beyond this first committed rectangle. Cleanup
  // must not write it back before the next layout effect captures the live geometry.
  if (!previous || duration === 0 || workspaceMotionReduced() || target.width <= 0 || target.height <= 0
    || (previous.x === target.x && previous.y === target.y && previous.width === target.width && previous.height === target.height)
    || (followPosition && previous.width === target.width && previous.height === target.height)) return () => undefined;
  const plan = rectMotionPlan(
    followPosition ? { ...previous, x: previous.x - target.x, y: previous.y - target.y } : previous,
    followPosition ? { ...target, x: 0, y: 0 } : target,
    settings.radius, material,
  );
  element.style.width = `${plan.width}px`;
  element.style.height = `${plan.height}px`;
  painted.delete(element);
  morphing.add(element);
  const animation = element.animate([plan.from, plan.to], {
    duration: settings.duration,
    easing: settings.easing,
    fill: "both",
  });
  // Native pending-play waits for a ready frame; forcing the prior document tick
  // can consume the whole morph while a heavy layout commit still blocks paint.
  const preference = matchMedia("(prefers-reduced-motion: reduce)");
  const reduce = () => { if (workspaceMotionReduced()) animation.finish(); };
  const observer = new MutationObserver(reduce);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-hub-motion"] });
  preference.addEventListener("change", reduce);
  const detach = () => { observer.disconnect(); preference.removeEventListener("change", reduce); };
  animation.onfinish = () => { detach(); animation.onfinish = null; commit(); animation.cancel(); morphing.delete(element); };
  // The next effect starts from the visible rectangle captured by the owner.
  // Disposing an interrupted transition must never restore its obsolete target.
  return () => { detach(); animation.onfinish = null; animation.cancel(); morphing.delete(element); painted.delete(element); };
}

/** A short inert paint snapshot leaves; no duplicate React source or media subscription is mounted. */
export function animateWorkspaceClose(stage: HTMLElement | null, id: string): void {
  if (!stage || workspaceMotionReduced()) return;
  const content = stage.querySelector<HTMLElement>(`[data-workspace-window="${CSS.escape(id)}"]`);
  const glass = content?.previousElementSibling;
  if (!content || !(glass instanceof HTMLElement) || !glass.classList.contains("workspace-material")) return;
  [glass, content].forEach((source, index) => {
    const ghost = source.cloneNode(true) as HTMLElement;
    ghost.inert = true;
    ghost.setAttribute("aria-hidden", "true");
    ghost.removeAttribute("data-workspace-window");
    ghost.querySelectorAll("video,audio,iframe,canvas").forEach(node => node.remove());
    ghost.querySelectorAll("[id]").forEach(node => node.removeAttribute("id"));
    ghost.querySelectorAll("[data-workspace-grip]").forEach(node => node.removeAttribute("data-workspace-grip"));
    ghost.classList.add("workspace-exit-ghost");
    ghost.style.zIndex = String(90 + index);
    stage.append(ghost);
    const transform = getComputedStyle(source).transform;
    const frames: Keyframe[] = [
      { transform, clipPath: "inset(0)", ...(index ? { opacity: 1 } : {}) },
      { transform: `${transform === "none" ? "" : transform} translateY(-6px)`, clipPath: "inset(0 0 100% 0)", ...(index ? { opacity: 0 } : {}) },
    ];
    const animation = ghost.animate(frames, { duration: 150, easing: "cubic-bezier(.22,1,.36,1)" });
    animation.onfinish = () => ghost.remove();
  });
}
