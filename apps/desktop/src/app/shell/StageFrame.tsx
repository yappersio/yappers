// The stage (design-system 9.2, 9.6, 7.6): the route's content in place (the
// router's Outlet), with the stage header the routes fill through
// `StageHeaderSlot` (the context column's toggle lives in the title bar,
// `HeaderContextToggle`), then the notice slot `StageNoticeSlot` fills (reserved while the route declares
// notices with `useStageNotices`). The stage
// is the query container `hub-stage`. It publishes its rectangle -- to the
// toast viewport (its bottom-end corner, raised above a composer) and to
// overlay sheets (they start below the title strip) -- from a ResizeObserver,
// never per frame, and signals a travel's arrival when no route claims it.

import { useLayoutEffect, useRef, useSyncExternalStore, type ReactNode, type RefObject } from "react";

import { setSheetAnchor } from "../../shared/ui/overlay/HubSheet";
import { setToastAnchor } from "../../shared/ui/overlay/toast";
import type { ContextMode } from "./ContextColumn";
import { mountHost } from "./NavColumn";
import { useStageHeaderPresent } from "./RegionSlots";
import { useShellArrivalFallback } from "./spaceTravel";

// ---------------------------------------------------------------------------
// What a route's stage declares: a composer (the toast deck rises above it)
// and notices (the notice slot keeps its line reserved). Each is a count of
// mounted declarations, set in a layout effect, so the frame commits once.

function createDeclaration() {
  let count = 0;
  const listeners = new Set<() => void>();
  const set = (next: number) => {
    count = next;
    for (const listener of listeners) listener();
  };
  return {
    useDeclare(present: boolean) {
      useLayoutEffect(() => {
        if (!present) return undefined;
        set(count + 1);
        return () => set(count - 1);
      }, [present]);
    },
    usePresent(): boolean {
      return useSyncExternalStore(
        (listener) => {
          listeners.add(listener);
          return () => listeners.delete(listener);
        },
        () => count > 0,
        () => false,
      );
    },
  };
}

const composerDeclaration = createDeclaration();
const noticeDeclaration = createDeclaration();
const contextControlsDeclaration = createDeclaration();

/** Call from a route whose stage shows a composer while `present` holds. */
export function useStageComposer(present: boolean): void {
  composerDeclaration.useDeclare(present);
}

/** Call from a route whose stage can show a notice (`StageNoticeSlot`) while `present` holds. */
export function useStageNotices(present: boolean): void {
  noticeDeclaration.useDeclare(present);
}

/** A route with its own Members/shared-content controls needs no generic side-panel toggle. */
export function useStageContextControls(present: boolean): void {
  contextControlsDeclaration.useDeclare(present);
}

/** Whether the route on the stage toggles the context column with controls of its own. */
export function useStageContextControlsPresent(): boolean {
  return contextControlsDeclaration.usePresent();
}

/** Whether the title bar shows the generic side-panel toggle (0.0.1 test #35). */
export function contextToggleVisible(mode: ContextMode, routeOwnsControls: boolean): boolean {
  return !routeOwnsControls && mode !== "none";
}

// ---------------------------------------------------------------------------

export interface StageFrameProps {
  pathname: string;
  headerHost: HTMLElement | null;
  noticeHost: HTMLElement | null;
  stageRef: RefObject<HTMLElement | null>;
  contentRef: RefObject<HTMLDivElement | null>;
  children: ReactNode;
}

export function StageFrame({
  pathname,
  headerHost,
  noticeHost,
  stageRef,
  contentRef,
  children,
}: StageFrameProps) {
  const composer = composerDeclaration.usePresent();
  const notices = noticeDeclaration.usePresent();
  const header = useStageHeaderPresent();
  const composerRef = useRef(composer);
  composerRef.current = composer;
  useShellArrivalFallback(pathname);

  useLayoutEffect(() => {
    const stage = stageRef.current;
    if (stage === null) return undefined;
    const publish = () => {
      const rect = stage.getBoundingClientRect();
      setToastAnchor({
        right: Math.max(0, window.innerWidth - rect.right),
        bottom: Math.max(0, window.innerHeight - rect.bottom),
        width: rect.width,
        composer: composerRef.current,
      });
      // An overlay sheet starts where the stage does, so its header shares the stage header's row.
      setSheetAnchor({ top: rect.top });
    };
    publish();
    const observer = new ResizeObserver(publish);
    observer.observe(stage);
    window.addEventListener("resize", publish);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", publish);
      setToastAnchor(null);
      setSheetAnchor(null);
    };
  }, [stageRef, composer]);

  return (
    <main
      ref={stageRef}
      data-scope="shell"
      data-part="stage"
      data-region="stage"
      data-has-composer={composer ? "" : undefined}
      tabIndex={-1}
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-stage"
    >
      <div
        data-scope="shell"
        data-part="stage-header"
        data-empty={header ? undefined : ""}
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-stage-header"
      >
        <div ref={mountHost(headerHost)} data-scope="shell" data-part="stage-header-host"
          className="hub-has-scope hub-scope-shell hub-has-part hub-part-stage-header-host"
        />
      </div>
      <div
        ref={mountHost(noticeHost)}
        data-scope="shell"
        data-part="notice"
        data-reserved={notices ? "" : undefined}
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-notice"
      />
      <div ref={contentRef} data-scope="shell" data-part="stage-content" className="product-view hub-has-scope hub-scope-shell hub-has-part hub-part-stage-content">
        {children}
      </div>
    </main>
  );
}
