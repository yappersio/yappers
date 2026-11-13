import { useEffect, useRef, useState, type DragEvent, type MouseEvent, type PointerEvent, type RefObject } from "react";
import { useI18n } from "../../i18n/I18nProvider";
import { uiLayoutStore, type UiLayoutCommitResult } from "../../state/layout/uiLayoutStore";
import { syncAnatomy } from "../../shared/ui/anatomy";
import { toast } from "../../shared/ui/overlay/toast";
import { getLayerRoots } from "../../shared/ui/overlay/useLayerRoot";
import { homeDropTarget } from "./homeDockOrder";
import { createHomeReorderScope, type HomeReorderLease } from "./homeReorderScope";

interface Gesture { lease: HomeReorderLease; source: string; pointerId: number; x: number; y: number; active: boolean; capture: HTMLElement; preview: HTMLElement | null; marked: HTMLElement | null }
interface Target { targetId: string | null; markerId: string; side: "before" | "after"; marker: HTMLElement }

export function useHomeSpaceReorder(accountId: string, list: RefObject<HTMLUListElement | null>, ids: readonly string[]) {
  const { messages } = useI18n();
  const text = messages.shell.switcher;
  const latest = useRef({ accountId, ids }); latest.current = { accountId, ids };
  const [owners] = useState(createHomeReorderScope);
  const drag = useRef<Gesture | null>(null);
  const suppressed = useRef<string | null>(null);
  const suppressTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  async function commit(lease: HomeReorderLease, action: Promise<UiLayoutCommitResult>) {
    const result = await action;
    if (!owners.isCurrent(lease, latest.current.accountId)) return;
    if (result.status === "failed") toast.show({ tone: "warning", title: text.layoutFailed, dedupeKey: "home:dock-layout" });
  }
  function disposeGesture() {
    const state = drag.current; drag.current = null;
    state?.marked?.removeAttribute("data-drop"); state?.preview?.remove();
    list.current?.removeAttribute("data-dragging");
    if (state?.capture.hasPointerCapture(state.pointerId)) state.capture.releasePointerCapture(state.pointerId);
  }
  // The window losing focus mid-press (Alt+Tab) ends the gesture: its release never comes here (#20).
  useEffect(() => {
    const hidden = () => { if (document.visibilityState === "hidden") disposeGesture(); };
    window.addEventListener("blur", disposeGesture);
    document.addEventListener("visibilitychange", hidden);
    return () => { window.removeEventListener("blur", disposeGesture); document.removeEventListener("visibilitychange", hidden); };
  }, []);
  useEffect(() => {
    const lease = owners.activate(accountId);
    return () => {
      owners.retire(lease);
      disposeGesture();
      if (suppressTimer.current !== null) clearTimeout(suppressTimer.current);
      suppressTimer.current = null; suppressed.current = null;
    };
  }, [accountId, owners]);
  function eligible(lease: HomeReorderLease, source: string, targetId: string | null) {
    const current = latest.current;
    return owners.isCurrent(lease, current.accountId) && current.accountId === accountId && current.ids.includes(source) &&
      (targetId === null || current.ids.includes(targetId));
  }
  function at(x: number, y: number, source: string, lease: HomeReorderLease): Target | null {
    const root = list.current, state = uiLayoutStore.getState();
    if (root === null || state.accountId !== accountId || state.document === null) return null;
    const painted = root.ownerDocument.elementsFromPoint(x, y).map((hit) => hit.closest<HTMLElement>("[data-home-space]"))
      .find((node) => node !== null && root.contains(node) && node.closest("[inert]") === null);
    if (painted == null || painted.dataset.homeSpace === undefined) return null;
    const rect = painted.getBoundingClientRect();
    const side = y < rect.top + rect.height / 2 ? "before" : "after";
    const next = homeDropTarget(state.document.dock, latest.current.ids, painted.dataset.homeSpace, side);
    if (!eligible(lease, source, next.targetId) || next.targetId === source) return null;
    const pinned = (id: string | null) => id !== null && state.document?.dock.pinned.some((ref) => ref.kind === "space" && ref.spaceId === id);
    if (pinned(source) !== pinned(next.targetId)) return null;
    const marker = [...root.querySelectorAll<HTMLElement>("[data-home-space]")].find((node) => node.dataset.homeSpace === next.markerId);
    return marker === undefined ? null : { ...next, marker };
  }
  const bindings = (id: string, name: string) => ({
    onPointerDown(event: PointerEvent<HTMLAnchorElement>) {
      if (event.button !== 0 || uiLayoutStore.getState().accountId !== accountId || uiLayoutStore.getState().hydration !== "ready") return;
      const lease = owners.capture(accountId);
      if (lease === null || !eligible(lease, id, null)) return;
      disposeGesture(); drag.current = { lease, source: id, pointerId: event.pointerId, x: event.clientX, y: event.clientY, active: false, capture: event.currentTarget, preview: null, marked: null };
    },
    onPointerMove(event: PointerEvent<HTMLAnchorElement>) {
      const state = drag.current;
      if (state === null || state.pointerId !== event.pointerId) return;
      // No button held: the release went elsewhere (Alt+Tab); never start a drag from it (#20).
      if (event.buttons === 0 || !eligible(state.lease, state.source, null)) { disposeGesture(); return; }
      if (!state.active) {
        if (Math.hypot(event.clientX - state.x, event.clientY - state.y) < 6) return;
        state.active = true; state.capture.setPointerCapture(state.pointerId); list.current?.setAttribute("data-dragging", "");
        const layer = getLayerRoots()?.drag;
        if (layer !== undefined) { const preview = document.createElement("div"); preview.dataset.scope = "switcher"; preview.dataset.part = "drag-preview"; syncAnatomy(preview); preview.textContent = name; layer.append(preview); state.preview = preview; }
      }
      event.preventDefault();
      state.preview?.style.setProperty("transform", `translate(${event.clientX + 12}px, ${event.clientY + 12}px)`);
      const next = at(event.clientX, event.clientY, state.source, state.lease);
      if (state.marked !== next?.marker) state.marked?.removeAttribute("data-drop");
      state.marked = next?.marker ?? null; next?.marker.setAttribute("data-drop", next.side);
    },
    onPointerUp(event: PointerEvent<HTMLAnchorElement>) {
      const state = drag.current; if (state === null || state.pointerId !== event.pointerId) return;
      const next = state.active ? at(event.clientX, event.clientY, state.source, state.lease) : null;
      if (state.active) { suppressed.current = id; if (suppressTimer.current !== null) clearTimeout(suppressTimer.current); suppressTimer.current = setTimeout(() => { if (owners.isCurrent(state.lease, latest.current.accountId)) suppressed.current = null; }, 0); }
      disposeGesture();
      if (next !== null) void commit(state.lease, uiLayoutStore.getState().dropHomeSpace(accountId, state.source, next.targetId, next.side, () => eligible(state.lease, state.source, next.targetId)));
    },
    onPointerCancel() { disposeGesture(); },
    onLostPointerCapture() { disposeGesture(); },
    onDragStart(event: DragEvent<HTMLAnchorElement>) { event.preventDefault(); },
    onClickCapture(event: MouseEvent<HTMLAnchorElement>) { if (suppressed.current === id) { suppressed.current = null; event.preventDefault(); event.stopPropagation(); } },
  });
  return { bindings };
}
