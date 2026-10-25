import { useLayoutEffect, useRef, type RefObject } from "react";
import type { WorkspaceProjection, WorkspaceRect } from "../model/types";
import { animateWorkspaceRect, readWorkspaceRectMotionSettings } from "./rectMotion";

interface Options {
  stage: RefObject<HTMLDivElement | null>;
  /** Account and Workspace together form the lifetime of these frame owners. */
  workspaceId: string;
  projection: WorkspaceProjection;
  movingId: string | null;
  resizing: boolean;
  active: boolean;
  origins: Map<string, WorkspaceRect>;
  pendingOrigin: WorkspaceRect | null;
  /**
   * The stage's measured size and gap. A change of it (the app window resized, the inspector
   * docked, the first measure after mount) re-tiles at once: only a change of the arrangement morphs.
   */
  stageKey: string;
}

interface FrameOwner {
  content: HTMLElement;
  material: HTMLElement;
  target: WorkspaceRect;
  moving: boolean;
  resizing: boolean;
  dispose(): void;
}

const sameRect = (a: WorkspaceRect, b: WorkspaceRect) => a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;

/** One read phase precedes every geometry write, so chat reflow cannot split the frame transaction. */
export function useWorkspaceRectMotion({ stage, workspaceId, projection, movingId, resizing, active, origins, pendingOrigin, stageKey }: Options): void {
  const owners = useRef(new Map<string, FrameOwner>());
  const scope = useRef<string | null>(null);
  const stageSeen = useRef(stageKey);

  useLayoutEffect(() => {
    const element = stage.current;
    const changedScope = scope.current !== workspaceId;
    const frames = [...(element?.querySelectorAll<HTMLElement>("[data-workspace-window]") ?? [])].flatMap(content => {
      const id = content.dataset.workspaceWindow!, material = content.previousElementSibling, target = projection.rects.get(id);
      if (!(material instanceof HTMLElement) || !material.classList.contains("workspace-material") || !target) return [];
      const candidate = changedScope ? undefined : owners.current.get(id);
      const previous = candidate?.content === content && candidate.material === material ? candidate : undefined;
      const moving = active && movingId === id, directResize = active && resizing;
      const changed = !previous || !sameRect(previous.target, target) || previous.moving !== moving || previous.resizing !== directResize;
      return [{ id, content, material, target, previous, moving, directResize, changed }];
    });
    const retained = new Set(frames.map(frame => frame.id));
    const removed = [...owners.current.keys()].some(id => !retained.has(id));
    const stageChanged = stageSeen.current !== stageKey;
    stageSeen.current = stageKey;
    if (!changedScope && !removed && frames.every(frame => !frame.changed)) return;

    // Read every presented rectangle and copy computed values before cancelling
    // any animation or writing dimensions on either the content or glass layer.
    const stageRect = element?.getBoundingClientRect();
    const measured = frames.map(frame => {
      const visible = frame.content.getBoundingClientRect();
      const from = frame.previous && stageRect
        ? { x: visible.left - stageRect.left, y: visible.top - stageRect.top, width: visible.width, height: visible.height }
        : origins.get(frame.id) ?? pendingOrigin;
      return { ...frame, from, contentSettings: readWorkspaceRectMotionSettings(frame.content), materialSettings: readWorkspaceRectMotionSettings(frame.material) };
    });

    // The remaining pass only disposes old effects and writes the new frames.
    for (const [id, owner] of owners.current) {
      const next = measured.find(frame => frame.id === id);
      if (changedScope || !next || next.previous !== owner) { owner.dispose(); owners.current.delete(id); }
    }
    scope.current = workspaceId;
    for (const frame of measured) if (frame.changed) frame.previous?.dispose();
    for (const frame of measured) {
      if (!frame.changed) continue;
      const duration = frame.directResize || stageChanged ? 0 : 250;
      const content = animateWorkspaceRect(frame.content, frame.from, frame.target, false, duration, frame.moving, frame.contentSettings);
      const material = animateWorkspaceRect(frame.material, frame.from, frame.target, true, duration, frame.moving, frame.materialSettings);
      owners.current.set(frame.id, { content: frame.content, material: frame.material, target: { ...frame.target }, moving: frame.moving, resizing: frame.directResize,
        dispose: () => { content(); material(); } });
    }
  }, [stage, workspaceId, projection, movingId, resizing, active, origins, pendingOrigin, stageKey]);

  useLayoutEffect(() => () => {
    for (const owner of owners.current.values()) owner.dispose();
    owners.current.clear(); scope.current = null;
  }, []);
}
