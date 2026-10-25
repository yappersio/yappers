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

/** A pointer moves the independent translation without cancelling the pickup size morph. */
export function paintWorkspaceRect(element: HTMLElement, rect: WorkspaceRect, followPosition: boolean): void {
  if (followPosition) {
    element.style.translate = `${rect.x}px ${rect.y}px`;
    if (element.getAnimations().some(animation => animation.playState === "running" || animation.playState === "paused" || animation.pending)) return;
    element.style.transform = "";
  } else {
    element.getAnimations().forEach(animation => { animation.onfinish = null; animation.cancel(); });
    element.style.translate = "";
    element.style.transform = `translate(${rect.x}px, ${rect.y}px)`;
  }
  element.style.width = `${rect.width}px`;
  element.style.height = `${rect.height}px`;
  element.style.clipPath = "";
}

/** Glass never scales or fades: its own sampling layer moves in a clipped envelope. */
export function animateWorkspaceRect(element: HTMLElement, previous: WorkspaceRect | null, rect: WorkspaceRect, material: boolean, duration: number, followPosition: boolean, settings: WorkspaceRectMotionSettings): () => void {
  element.style.translate = followPosition ? `${rect.x}px ${rect.y}px` : "";
  const commit = () => {
    element.style.width = `${rect.width}px`;
    element.style.height = `${rect.height}px`;
    element.style.transform = followPosition ? "" : `translate(${rect.x}px, ${rect.y}px)`;
    element.style.clipPath = "";
  };
  commit();
  // Direct manipulation may move beyond this first committed rectangle. Cleanup
  // must not write it back before the next layout effect captures the live geometry.
  if (!previous || duration === 0 || workspaceMotionReduced() || rect.width <= 0 || rect.height <= 0
    || (previous.x === rect.x && previous.y === rect.y && previous.width === rect.width && previous.height === rect.height)
    || (followPosition && previous.width === rect.width && previous.height === rect.height)) return () => undefined;
  const plan = rectMotionPlan(
    followPosition ? { ...previous, x: previous.x - rect.x, y: previous.y - rect.y } : previous,
    followPosition ? { ...rect, x: 0, y: 0 } : rect,
    settings.radius, material,
  );
  element.style.width = `${plan.width}px`;
  element.style.height = `${plan.height}px`;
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
  animation.onfinish = () => { detach(); animation.onfinish = null; commit(); animation.cancel(); };
  // The next effect starts from the visible rectangle captured by the owner.
  // Disposing an interrupted transition must never restore its obsolete target.
  return () => { detach(); animation.onfinish = null; animation.cancel(); };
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
