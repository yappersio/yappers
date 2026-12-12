// The context column (design-system 7.7, 9.6, 9.8): what a route renders
// through `ContextSlot`, docked as a column whose width is reserved and never
// follows its content (the experience's `--hub-layout-aside-w`, then the
// user's session-only resize), or, below the docking width, an overlay
// sheet the stage header's toggle opens. Hiding the docked column is an
// explicit user action. Either way the slot's content lives in one stable
// host element that moves between the two, so it never remounts. A route
// without a ContextSlot releases the column.

import { useCallback, useContext, useId, useLayoutEffect, useRef } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubSheet } from "../../shared/ui/overlay/HubSheet";
import { HubVisuallyHidden } from "../../shared/ui/primitive/HubVisuallyHidden";
import { layerStack } from "../../shared/ui/overlay/layerStack";
import { withUserText } from "../../shared/ui/primitive/withUserText";
import { runContextEscape } from "./contextEscape";
import { setContextLeadingHost, setContextTrailingHost } from "./contextLeading";
import { createContextInertRestore, type ContextInertRestore } from "./contextHostInert";
import { mountHost } from "./NavColumn";
import type { ContextColumnMode } from "./RegionSlots";
import { useContextSwap } from "./routeTransition";
import { DockMotionContext } from "./dockMotionContext";

export type ContextMode = ContextColumnMode;

export interface ContextColumnProps {
  mode: ContextMode;
  /** The slot's title, naming the column; null when no route renders one. */
  title: string | null;
  /** The user-written name inside the title, drawn as typed. */
  titleName?: string | null;
  host: HTMLElement | null;
  /** Docked: the user hid the column. Overlay: the sheet is closed. */
  shown: boolean;
  onShownChange(shown: boolean): void;
  regionRef(element: HTMLDivElement | null): void;
  /**
   * The overlay floats over a route that must never reflow under it (Canvas, 0.0.1 test #151):
   * it slides in from the window's end edge, whichever Canvas window's tool opened it.
   */
  floating?: boolean;
}

export function ContextColumn({ mode, title, titleName, host, shown, onShownChange, regionRef, floating = false }: ContextColumnProps) {
  const dockMotion = useContext(DockMotionContext);
  const retained = mode !== "overlay" && dockMotion?.mounted === true;
  const dockedPresentation = mode === "docked" || (mode === "none" && retained);
  const { messages } = useI18n();
  const titleId = useId();
  const text = messages.shell.context;
  const label = title ?? text.fallback;
  const content = useRef<HTMLDivElement | null>(null);
  const inertRestore = useRef<ContextInertRestore | null>(null);
  useContextSwap(title, content, shown);
  useLayoutEffect(() => {
    const restore = createContextInertRestore(layerStack);
    inertRestore.current = restore;
    restore.attach(content.current);
    return () => {
      restore.dispose();
      if (inertRestore.current === restore) inertRestore.current = null;
    };
  }, []);
  const heading = (
    <HubVisuallyHidden id={titleId} as="h2">
      {label}
    </HubVisuallyHidden>
  );
  const mount = useCallback((element: HTMLDivElement | null) => {
    content.current = element;
    mountHost(host)(element);
    inertRestore.current?.attach(element);
  }, [host]);
  const body = (
    <div
      ref={mount}
      data-scope="shell"
      data-part="context-content"
      data-morph-content=""
      className="hub-has-scope hub-scope-shell hub-has-part hub-part-context-content"
    />
  );

  return (
    <>
      <div
        ref={regionRef}
        data-scope="shell"
        data-part="context"
        data-region="context"
        data-state={dockedPresentation && (shown || retained) ? "docked" : "released"}
        style={retained && !shown ? dockMotion?.exitStyle() : undefined}
        className="hub-has-scope hub-scope-shell hub-has-part hub-part-context"
      >
        {dockedPresentation && (
          <HubSheet
            presentation="docked"
            open={shown}
            retainDocked={retained}
            onDockedElement={dockMotion?.attach}
            onDockedLayout={dockMotion?.layout}
            id="hub-shell-context"
            header={null}
            labelledBy={titleId}
            resizable
            resizeLabel={text.resize}
            onEscape={runContextEscape}
            onClose={() => onShownChange(false)}
          >
            {heading}
            {body}
          </HubSheet>
        )}
      </div>
      {mode === "overlay" && (
        <HubSheet
          presentation="overlay"
          open={shown}
          id="hub-shell-context-overlay"
          title={withUserText(label, titleName)}
          // The content's own start of this one header row (`ContextLeading`); empty, it takes no room.
          leading={<span ref={setContextLeadingHost} data-scope="sheet" data-part="leading"
            className="hub-has-scope hub-scope-sheet hub-has-part hub-part-leading"
          />}
          trailing={<span ref={setContextTrailingHost} data-scope="sheet" data-part="trailing"
            className="hub-has-scope hub-scope-sheet hub-has-part hub-part-trailing"
          />}
          closeLabel={text.close}
          width="context"
          origin={floating ? "edge" : "control"}
          // A Canvas window's own tools swap the panel in place rather than closing it.
          inside={(target) =>
            target instanceof Element && target.closest(
              '[data-shell-part="context-toggle"], [data-scope="shell"][data-part="stage-header"] [data-scope="channel-header"], [data-scope="messages-header"], .workspace-window-actions',
            ) !== null
          }
          // The content's own step back comes first; then Escape closes the sheet.
          onEscape={(event) => {
            if (event.target instanceof Element && event.target.closest(
              '[data-scope="space-search-field"][data-part="root"][data-state="open"]',
            ) !== null) return false;
            if (!runContextEscape()) onShownChange(false);
            return true;
          }}
          onClose={() => onShownChange(false)}
        >
          {body}
        </HubSheet>
      )}
    </>
  );
}
