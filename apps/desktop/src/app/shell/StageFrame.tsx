// The stage (design-system 9.2, 9.6, 7.6): the route's content in place (the
// router's Outlet), with the stage header the routes fill through
// `StageHeaderSlot` and the details toggle of the context column, then the
// notice slot `StageNoticeSlot` fills (reserved while the route declares
// notices with `useStageNotices`). The stage
// is the query container `hub-stage`. It publishes its rectangle -- to the
// toast viewport (its bottom-end corner, raised above a composer) and to
// overlay sheets (they start below the title strip) -- from a ResizeObserver,
// never per frame, and signals a travel's arrival when no route claims it.

import { PanelRightClose, PanelRightOpen } from "lucide-react";
import { FloatingFocusManager, FloatingPortal, useFloating } from "@floating-ui/react";
import { useId, useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode, type RefObject } from "react";
import { useStore } from "zustand";

import { useI18n } from "../../i18n/I18nProvider";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { setSheetAnchor } from "../../shared/ui/overlay/HubSheet";
import { setToastAnchor } from "../../shared/ui/overlay/toast";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import type { ContextMode } from "./ContextColumn";
import { mountHost } from "./NavColumn";
import { useShellMetrics, useStageHeaderPresent } from "./RegionSlots";
import { useShellArrivalFallback } from "./spaceTravel";
import { useSpanningStageHeader } from "./spanningStageHeader";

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

/** A route with its own Members/shared-content controls needs no generic side-panel arrow. */
export function useStageContextControls(present: boolean): void {
  contextControlsDeclaration.useDeclare(present);
}

export function stageContextToggleVisible(
  mode: ContextMode,
  policy: "always" | "overlay",
  routeOwnsControls: boolean,
): boolean {
  return !routeOwnsControls && mode !== "none" && (mode !== "docked" || policy !== "overlay");
}

/** Horizon's channel header belongs to the stage box, including during travel. */
export function stageHeaderSpans(routeOwnsControls: boolean, experience: string): boolean {
  return routeOwnsControls && experience !== "horizon";
}

export function stageSheetAnchorTop(stageTop: number, routeOwnsControls: boolean, headerHeight: number): number {
  return stageTop + (routeOwnsControls ? headerHeight : 0);
}

// ---------------------------------------------------------------------------

export interface StageFrameProps {
  pathname: string;
  headerHost: HTMLElement | null;
  noticeHost: HTMLElement | null;
  stageRef: RefObject<HTMLElement | null>;
  contentRef: RefObject<HTMLDivElement | null>;
  context: { mode: ContextMode; shown: boolean; toggle(): void };
  children: ReactNode;
}

export function StageFrame({
  pathname,
  headerHost,
  noticeHost,
  stageRef,
  contentRef,
  context,
  children,
}: StageFrameProps) {
  const { messages } = useI18n();
  const { contextToggle } = useShellMetrics();
  const composer = composerDeclaration.usePresent();
  const notices = noticeDeclaration.usePresent();
  const contextControls = contextControlsDeclaration.usePresent();
  const experience = useStore(appliedAppearanceStore, (state) => state.effective.experience);
  const header = useStageHeaderPresent();
  const headerRef = useRef<HTMLDivElement | null>(null);
  const span = useSpanningStageHeader(stageHeaderSpans(contextControls, experience), stageRef, headerRef, headerHost);
  const floatingHeader = useFloating({ open: span !== null });
  const [headerPortalRoot, setHeaderPortalRoot] = useState<HTMLElement | null>(null);
  const spanningHeaderId = useId();
  const stageBodyId = useId();
  const composerRef = useRef(composer);
  composerRef.current = composer;
  useShellArrivalFallback(pathname);

  // This header owns its portal subtree. Release its empty intermediate
  // Floating UI containers as well when it leaves this shell root.
  const spanRoot = span?.root;
  useLayoutEffect(() => {
    if (spanRoot === undefined) {
      setHeaderPortalRoot(null);
      return;
    }
    const root = spanRoot.ownerDocument.createElement("div");
    root.dataset.shellSpanningRoot = "";
    spanRoot.append(root);
    setHeaderPortalRoot(root);
    return () => root.remove();
  }, [spanRoot]);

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
      const headerHeight = span?.height ?? headerRef.current?.getBoundingClientRect().height ?? 0;
      setSheetAnchor({ top: stageSheetAnchorTop(rect.top, contextControls, headerHeight) });
    };
    publish();
    const observer = new ResizeObserver(publish);
    observer.observe(stage);
    if (headerRef.current !== null) observer.observe(headerRef.current);
    window.addEventListener("resize", publish);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", publish);
      setToastAnchor(null);
      setSheetAnchor(null);
    };
  }, [stageRef, composer, contextControls, span?.height]);

  const text = messages.shell.context;
  // An experience whose concept toggles the docked column with its own button
  // keeps the shell's toggle for the overlay only (`ShellMetrics.contextToggle`).
  const toggle =
    !stageContextToggleVisible(context.mode, contextToggle, contextControls) ? null : (
      <HubIconButton
        size="sm"
        data-shell-part="context-toggle"
        label={context.shown ? text.hide : text.show}
        pressed={context.shown}
        aria-controls={context.mode === "docked" ? "hub-shell-context" : undefined}
        icon={
          context.shown ? <PanelRightClose size={16} aria-hidden="true" /> : <PanelRightOpen size={16} aria-hidden="true" />
        }
        onClick={context.toggle}
      />
    );

  return (
    <main
      ref={stageRef}
      data-scope="shell"
      data-part="stage"
      data-region="stage"
      aria-owns={span === null ? undefined : `${spanningHeaderId} ${stageBodyId}`}
      data-has-composer={composer ? "" : undefined}
      tabIndex={-1}
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-stage"
    >
      <div
        ref={headerRef}
        data-scope="shell"
        data-part="stage-header"
        data-empty={header ? undefined : ""}
        data-placeholder={span === null ? undefined : ""}
        style={span === null ? undefined : { height: span.height }}
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-stage-header"
      >
        {span === null ? (
          <>
            <div ref={mountHost(headerHost)} data-scope="shell" data-part="stage-header-host"
              className="hub-has-scope hub-scope-shell hub-has-part hub-part-stage-header-host"
            />
            {toggle !== null && <div data-scope="shell" data-part="stage-header-end"
              className="hub-has-scope hub-scope-shell hub-has-part hub-part-stage-header-end"
            >{toggle}</div>}
          </>
        ) : (
          <>
            <span aria-hidden="true" style={{ display: "block", width: 0, height: span.height, flex: "none" }} />
            <FloatingPortal root={headerPortalRoot} preserveTabOrder>
              <FloatingFocusManager
                context={floatingHeader.context}
                modal={false}
                initialFocus={-1}
                returnFocus={false}
                closeOnFocusOut={false}
              >
                <div
                  id={spanningHeaderId}
                  ref={floatingHeader.refs.setFloating}
                  data-scope="shell"
                  data-part="stage-header"
                  data-region="stage"
                  data-spanning=""
                  data-layout={span.layout}
                  style={span.style}
                  className="hub-has-scope hub-scope-shell hub-has-part hub-part-stage-header"
                >
                  <div ref={mountHost(headerHost)} data-scope="shell" data-part="stage-header-host"
                    className={
                      "hub-has-scope " +
                      "hub-scope-shell " +
                      "hub-has-part " +
                      "hub-part-stage-header-host"
                    }
                  />
                </div>
              </FloatingFocusManager>
            </FloatingPortal>
          </>
        )}
      </div>
      <div
        ref={mountHost(noticeHost)}
        data-scope="shell"
        data-part="notice"
        data-reserved={notices ? "" : undefined}
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-notice"
      />
      <div id={stageBodyId} ref={contentRef} data-scope="shell" data-part="stage-content" className="product-view hub-has-scope hub-scope-shell hub-has-part hub-part-stage-content">
        {children}
      </div>
    </main>
  );
}
