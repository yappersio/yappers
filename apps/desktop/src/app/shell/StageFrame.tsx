// The stage (design-system 9.2, 9.6, 7.6): the route's content in place (the
// router's Outlet), with the stage header the routes fill through
// `StageHeaderSlot` (the context column's toggle lives in the title bar,
// `HeaderActivityToggle`), then the notice slot `StageNoticeSlot` fills (reserved while the route declares
// notices with `useStageNotices`). The stage
// is the query container `hub-stage`. It publishes its rectangle -- to the
// toast viewport (its bottom-end corner, raised above a composer) and to
// overlay sheets (they start below the title strip) -- from a ResizeObserver,
// never per frame, and signals a travel's arrival when no route claims it.

import { useLayoutEffect, useRef, useSyncExternalStore, type ReactNode, type RefObject } from "react";

import { setSheetAnchor } from "../../shared/ui/overlay/HubSheet";
import { setToastAnchor } from "../../shared/ui/overlay/toast";
import { mountHost } from "./NavColumn";
import { useStageHeaderPresent } from "./RegionSlots";
import { useShellArrivalFallback } from "./spaceTravel";
import { subscribeWebxdcPaneInset, webxdcPaneInset } from "../../features/webxdc/paneLayout";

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

/** Call from a route whose stage shows a composer while `present` holds. */
export function useStageComposer(present: boolean): void {
  composerDeclaration.useDeclare(present);
}

/** Call from a route whose stage can show a notice (`StageNoticeSlot`) while `present` holds. */
export function useStageNotices(present: boolean): void {
  noticeDeclaration.useDeclare(present);
}

// ---------------------------------------------------------------------------

/**
 * Where toasts and an overlay sheet anchor: beside the stage, a sheet's header on its row. A docked
 * mini app pane takes the stage's end edge, so the deck moves to its start side.
 */
function publishStageAnchors(rect: DOMRect, composer: boolean): void {
  const pane = webxdcPaneInset();
  setToastAnchor({
    right: Math.max(0, window.innerWidth - rect.right) + pane,
    bottom: Math.max(0, window.innerHeight - rect.bottom),
    width: Math.max(0, rect.width - pane),
    composer,
  });
  setSheetAnchor({ top: rect.top });
}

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

  // The stage's box, read only where layout is already done (a resize observation): a commit
  // never measures it. A composer coming or going republishes the box last read.
  const stageBox = useRef<DOMRect | null>(null);
  useLayoutEffect(() => {
    const stage = stageRef.current;
    if (stage === null) return undefined;
    const read = () => {
      stageBox.current = stage.getBoundingClientRect();
      publishStageAnchors(stageBox.current, composerRef.current);
    };
    const observer = new ResizeObserver(read);
    observer.observe(stage);
    window.addEventListener("resize", read);
    const stopPane = subscribeWebxdcPaneInset(() => {
      if (stageBox.current !== null) publishStageAnchors(stageBox.current, composerRef.current);
    });
    return () => {
      stopPane();
      observer.disconnect();
      window.removeEventListener("resize", read);
      stageBox.current = null;
      setToastAnchor(null);
      setSheetAnchor(null);
    };
  }, [stageRef]);
  useLayoutEffect(() => {
    if (stageBox.current !== null) publishStageAnchors(stageBox.current, composer);
  }, [composer]);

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
