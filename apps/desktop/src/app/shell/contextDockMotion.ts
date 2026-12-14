// One animation owns the docked sheet. The shell grid takes the final layout
// once, including the stage and nav. Neither its descendants nor the glass
// backdrop need inverse transforms or an animation-frame measurement.
import { useCallback, useLayoutEffect, useMemo, useRef, type CSSProperties, type RefObject } from "react";
import { useStore } from "zustand";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { switchStatusStore } from "../../shared/theme/experienceSwitch";
import { useHubMotion } from "../../shared/ui/motion/useHubMotion";
import { tokenTime, useOverlayPresence, type OverlayExitAnimation } from "../../shared/ui/overlay/useHubFloating";
import { portalStore } from "../../shared/ui/portal/portalStore";
import type { DockMotion } from "./dockMotionContext";
import { useContextColumn } from "./RegionSlots";
import { cancelPanelSwap } from "./routeTransition";

type Run = { animation: Animation; open: boolean };

export class ContextDockController {
  mode = "none";
  reduced = false;
  private goal: boolean | null = null;
  private root: HTMLElement | null = null;
  private dock: HTMLElement | null = null;
  private exitBox: CSSProperties | undefined;
  private run: Run | null = null;
  private resize: ResizeObserver | null = null;
  private releasePortal?: () => void;
  private releaseSwitch?: () => void;
  private opener: HTMLElement | null = null;
  private focusInside = false;

  readonly ownedExit = (): OverlayExitAnimation[] =>
    this.run?.open === false ? [this.run.animation] : [];

  readonly exitStyle = () => this.exitBox;

  // Layout coordinates ignore the sheet's transform and already use the
  // containing block's CSS pixels, including at non-default zoom.
  private record = () => {
    const region = this.dock?.parentElement;
    if (!this.goal || !region || !region.offsetWidth || !region.offsetHeight) return;
    this.exitBox = {
      position: "absolute", gridArea: "auto",
      left: region.offsetLeft, top: region.offsetTop,
      width: region.offsetWidth, height: region.offsetHeight,
    };
  };

  readonly attachDock = (node: HTMLElement | null) => {
    if (this.dock === node) return;
    this.stop();
    this.resize?.disconnect();
    this.resize = null;
    this.dock = node;
    this.exitBox = undefined;
    if (node?.parentElement) {
      // The callback updates only a cached exit rectangle. It never changes
      // the observed region, re-observes it, or requests a React render.
      this.resize = new ResizeObserver(this.record);
      this.resize.observe(node.parentElement);
    }
  };

  private onFocus = (event: FocusEvent) => {
    this.focusInside = this.dock?.contains(event.target as Node) ?? false;
  };

  private onPointer = (event: PointerEvent) => {
    if ((event.target as Element).closest('[data-scope="sheet"][data-part="resize-handle"]')) this.stop();
  };

  // A look or viewport change can move the region without changing its
  // size. Re-arm once so offset reads happen after layout, outside React's
  // commit and the switch store's synchronous notifications.
  private refreshBounds = () => {
    const region = this.dock?.parentElement;
    if (!this.goal || !region || !this.resize) return;
    this.resize.disconnect();
    this.resize.observe(region);
  };

  private onResize = () => {
    this.stop();
    this.refreshBounds();
  };

  private bind(root: HTMLElement) {
    if (this.root === root) return;
    if (this.root) this.unbind();
    this.root = root;
    root.addEventListener("focusin", this.onFocus);
    root.addEventListener("pointerdown", this.onPointer);
    window.addEventListener("resize", this.onResize);
    this.releasePortal = portalStore.subscribe(({ phase }) => {
      if (phase !== "idle") this.stop();
    });
    this.releaseSwitch = switchStatusStore.subscribe(({ phase }) => {
      if (phase !== "idle") this.stop();
      else this.refreshBounds();
    });
  }

  update(root: HTMLElement | null, mode: string, shown: boolean, reduced: boolean) {
    this.mode = mode;
    this.reduced = reduced;
    if (root) this.bind(root);
    if (mode === "overlay" || reduced) this.stop();
    if (this.goal === null || mode === "overlay") this.goal = mode === "docked" && shown;
  }

  readonly onDockLayout = (node: HTMLElement, open: boolean) => {
    const root = node.closest<HTMLElement>('[data-scope="shell"][data-part="root"]');
    if (!root) return;
    this.bind(root);
    this.attachDock(node);
    const before = this.goal;
    this.goal = open;
    if (open && before === false && switchStatusStore.getState().phase === "idle") this.record();
    if (before === null || before === open) return;
    if (open && document.activeElement instanceof HTMLElement && !node.contains(document.activeElement)) {
      this.opener = document.activeElement;
    }
    if (!open && this.focusInside && (document.activeElement === document.body || node.contains(document.activeElement))) {
      if (this.opener?.isConnected && !this.opener.closest("[inert]")) this.opener.focus({ preventScroll: true });
    }
    cancelPanelSwap(node);
    if (this.reduced || this.mode === "overlay" || (open && this.mode !== "docked") ||
        document.documentElement.dataset.hubMotion === "reduced" ||
        window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ||
        portalStore.getState().phase !== "idle" || switchStatusStore.getState().phase !== "idle") {
      this.stop();
      return;
    }
    const duration = tokenTime(root, open ? "--hub-motion-utility" : "--hub-motion-control");
    if (duration <= 0) { this.stop(); return; }

    let animation = this.run?.animation;
    if (animation && animation.playState !== "idle") {
      // Reverse the existing timeline, including a retained exit. No sampled
      // transform, competing handle, or new start position at the other edge.
      animation.reverse();
    } else {
      const hidden = { transform: "translateX(100%)", opacity: 0 };
      const shown = { transform: "translateX(0%)", opacity: 1 };
      const easing = getComputedStyle(root).getPropertyValue("--hub-ease-standard").trim() || "ease-out";
      animation = node.animate(open ? [hidden, shown] : [shown, hidden], { duration, easing, fill: "both" });
    }
    root.dataset.contextMotion = "busy";
    const run = { animation, open };
    this.run = run;
    const finish = () => {
      if (this.run !== run) return;
      delete root.dataset.contextMotion;
      // Hold the closed pose only until the retained node detaches.
      if (open || animation.playState === "idle") this.stop();
    };
    void animation.finished.then(finish, finish);
  };

  private stop() {
    const run = this.run;
    this.run = null;
    if (!run) return;
    run.animation.cancel();
    if (this.root) delete this.root.dataset.contextMotion;
  }

  appearanceChanged() {
    this.stop();
    this.refreshBounds();
  }

  private unbind() {
    this.stop();
    this.releasePortal?.();
    this.releaseSwitch?.();
    this.root?.removeEventListener("focusin", this.onFocus);
    this.root?.removeEventListener("pointerdown", this.onPointer);
    window.removeEventListener("resize", this.onResize);
    this.root = null;
  }

  dispose() {
    this.unbind();
    this.attachDock(null);
    this.goal = null;
    this.opener = null;
    this.focusInside = false;
  }
}

/** This optional leaf publishes motion; loading it never replaces the shell or its portals. */
export function ContextDockMotionOwner({root, onMotion}: {
  root:RefObject<HTMLDivElement | null>; onMotion(motion:DockMotion | null):void;
}) {
  const motion = useContextDockMotion(root);
  useLayoutEffect(() => { onMotion(motion); }, [motion,onMotion]);
  useLayoutEffect(() => () => onMotion(null), [onMotion]);
  return null;
}

export function useContextDockMotion(root:RefObject<HTMLDivElement | null>, enabled = true): DockMotion {
  const context = useContextColumn();
  const motion = useHubMotion();
  const appearance = useStore(appliedAppearanceStore, ({effective}) =>
    `${effective.look}:${effective.material}:${effective.density}:${effective.dpr}`);
  const controller = useRef<ContextDockController | null>(null);
  if (controller.current === null) controller.current = new ContextDockController();
  const current = controller.current;
  current.mode = enabled ? context.mode : "none";
  current.reduced = motion.reduced;
  const element = useRef<Element | null>(null);
  const attach = useCallback((node: HTMLElement | null) => {
    element.current = node;
    if (node) current.attachDock(node);
    else {
      // React can replay the ref for the same mounted sheet in one commit.
      // A transient null must not cancel its entrance before the first frame.
      queueMicrotask(() => { if (element.current === null) current.attachDock(null); });
    }
  }, [current]);
  const presence = useOverlayPresence(enabled && context.mode === "docked" && context.shown, element, false, current.ownedExit);
  useLayoutEffect(() => {
    if (!enabled) { current.dispose(); return; }
    current.update(root.current?.closest<HTMLElement>('[data-scope="shell"][data-part="root"]') ?? null,
      context.mode,context.shown,motion.reduced);
  }, [current,enabled,context.mode,context.shown,motion.reduced,root]);
  const previousAppearance = useRef(appearance);
  useLayoutEffect(() => {
    if (previousAppearance.current !== appearance) current.appearanceChanged();
    previousAppearance.current = appearance;
  }, [current,appearance]);
  useLayoutEffect(() => () => current.dispose(), [current]);
  return useMemo(() => ({mounted:presence.mounted, attach, layout:current.onDockLayout,
    exitStyle:current.exitStyle}), [presence.mounted,attach,current]);
}
