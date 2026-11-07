import { anatomyProps } from "../anatomy";
// Sheet (design-system 7.7): one component, two presentations.
//   - Docked: the context column's content, in place (`role="complementary"`),
//     never sized by its content; optionally resizable from its start edge
//     (a separator: arrows +-16 px, Home and End; the width lives in session
//     memory only). The column is persistent, not a dismissible layer: it
//     is not registered with the layer stack, and `onEscape` acts only while
//     focus is inside it, so every other Escape keeps travelling.
//   - Overlay: slides in from the end edge into the sheet layer, non-modal
//     with light dismiss; modal while it holds a dirty form (then dialog
//     rules apply: a backdrop, a focus trap, the layers below inert). The
//     flag is live: turning it on or off never remounts the content. Width:
//     the context column's, or 480 px (Space settings). It starts below the
//     title strip (`setSheetAnchor`).
// Opening an overlay moves focus to the title; closing returns it to the
// opener. Escape closes it through the layer stack.

import { FloatingPortal } from "@floating-ui/react";
import { CloseIcon } from "../icons/HubIcons";
import { ArrowLeft } from "lucide-react";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import {
  createContext,
  useCallback,
  useContext,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type HTMLAttributes,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent,
  type ReactNode,
} from "react";

import { recentPress } from "../motion/morphOrigin";
import { layerStack, useLayer } from "./layerStack";
import { playFrameMorph, useOverlayPresence } from "./useHubFloating";
import { getLayerRoots, useLayerRoot } from "./useLayerRoot";

export type SheetPresentation = "docked" | "overlay";

/**
 * A sheet that hosts other content (the Utility Layer's inspector, the
 * shell's context column): frames inside draw no sheet of their own.
 */
export interface SheetHost {
  presentation: SheetPresentation;
}

/** Provided by the hosting sheet to the frames inside it. */
export const SheetHostContext = createContext<SheetHost | null>(null);

export function useSheetHost(): SheetHost | null {
  return useContext(SheetHostContext);
}

/**
 * The padded content of a sheet (the spacing standard's panel inset on every side, the group gap
 * between its children), so the text of every inspector starts on the same line in every look.
 * An inspector that draws no inset of its own roots its content here (the device inspector, a
 * packet's details); a list that runs edge to edge (the members panel) does not.
 */
export function SheetPanel(props: HTMLAttributes<HTMLDivElement>) {
  return <div {...anatomyProps("div", {
...(props),
"data-scope": "sheet",
"data-part": "panel"
})} />;
}

/**
 * Where the stage starts, in viewport pixels from the top (P2A publishes it
 * when its title strip lays out): overlay sheets start below it and never
 * cover the title strip or its toggles. `null` returns to the default.
 */
export function setSheetAnchor(anchor: { top: number } | null): void {
  const root = getLayerRoots()?.sheet;
  if (root === undefined) return;
  if (anchor === null) root.style.removeProperty("--hub-stage-top");
  else root.style.setProperty("--hub-stage-top", `${anchor.top}px`);
}

/**
 * The end-side overlay sheets on screen, by width: `body[data-sheet-cover]` names the widest, so
 * a chat on the stage gives up the width the sheet covers (messages-conversation.css). An
 * attribute the sheet sets, not a `body:has()` rule: Chromium re-checked such a rule, and restyled
 * the whole document, whenever any overlay's status changed.
 */
const sheetCovers = new Map<symbol, "480" | "context">();

function publishSheetCover(): void {
  const widths = [...sheetCovers.values()];
  if (widths.length === 0) delete document.body.dataset.sheetCover;
  else document.body.dataset.sheetCover = widths.includes("480") ? "480" : "context";
}

/** Resize step and bounds of a docked sheet (logic values, px). */
const RESIZE_STEP = 16;
const RESIZE_MIN = 240;
const RESIZE_MAX = 640;

/** Resized widths by sheet id, for this session only (never written to the layout document). */
const sessionWidths = new Map<string, number>();

export interface HubSheetProps {
  presentation: SheetPresentation;
  open: boolean;
  onClose(): void;
  /**
   * Escape handling instead of `onClose`; returns whether the key was
   * handled. Docked, it runs only while focus is inside the column.
   */
  onEscape?(event: globalThis.KeyboardEvent): boolean;
  /** Overlay: further nodes that count as inside for light dismiss (the toggle that opened it). */
  inside?(target: Node): boolean;
  /** The title (the built-in header); leave it out when `header` draws its own. */
  title?: ReactNode;
  /** The built-in header's start, before the title (a content's Back). */
  leading?: ReactNode;
  /** The built-in header's end, before the close button (a content's own header controls). */
  trailing?: ReactNode;
  description?: string;
  /** A header of the caller's own instead of the title row (then name the sheet with `labelledBy`); `null`: none. */
  header?: ReactNode;
  labelledBy?: string;
  footer?: ReactNode;
  /** Overlay only: modal while it holds a dirty form. Live: it may change while the sheet is open. */
  modal?: boolean;
  /**
   * Overlay: grow out of the control the reader pressed to open it (the default), or slide in
   * from the sheet's edge whatever opened it.
   */
  origin?: "control" | "edge";
  /** Overlay width: the context column's, or 480 px. */
  width?: "context" | 480;
  /** The edge an overlay slides from. */
  side?: "end" | "start";
  /** Docked only: a resize handle on the start edge; needs `id` (the remembered width's key). */
  resizable?: boolean;
  resizeLabel?: string;
  /** The close button's name; the built-in header shows it when given. */
  closeLabel?: string;
  id?: string;
  /** Extra hooks on the content element (`data-utility-*`). */
  contentProps?: Record<`data-${string}`, string | undefined>;
  /** A feature's own class on the content, for its legacy rules until its owner rebuilds them. */
  className?: string;
  children: ReactNode;
  /** Coordinated dock only: retain its exiting presentation without changing logical visibility. */
  retainDocked?: boolean;
  onDockedElement?(element: HTMLElement | null): void;
  onDockedLayout?(element: HTMLElement, open: boolean): void;
}

export function HubSheet(props: HubSheetProps) {
  if (props.presentation === "docked") return props.open || props.retainDocked ? <DockedSheet {...props} /> : null;
  return <OverlaySheet {...props} />;
}

function SheetHeader({
  titleId,
  title,
  leading,
  trailing,
  description,
  header,
  closeLabel,
  onClose,
}: Pick<HubSheetProps, "title" | "leading" | "trailing" | "description" | "header" | "closeLabel" | "onClose"> & {
  titleId: string;
}) {
  if (header === null) return null;
  if (header !== undefined) {
    return (
      <div data-scope="sheet" data-part="header" className="hub-has-scope hub-scope-sheet hub-has-part hub-part-header">
        {header}
      </div>
    );
  }
  return (
    <header data-scope="sheet" data-part="header" className="hub-has-scope hub-scope-sheet hub-has-part hub-part-header">
      {leading}
      <div data-scope="sheet" data-part="heading" className="hub-has-scope hub-scope-sheet hub-has-part hub-part-heading">
        <h2 id={titleId} tabIndex={-1} data-scope="sheet" data-part="title" className="hub-has-scope hub-scope-sheet hub-has-part hub-part-title">
          {title}
        </h2>
        {description !== undefined && (
          <p data-scope="sheet" data-part="description" className="hub-has-scope hub-scope-sheet hub-has-part hub-part-description">
            {description}
          </p>
        )}
      </div>
      {trailing}
      {closeLabel !== undefined && (
        <button type="button" aria-label={closeLabel} data-scope="sheet" data-part="close" onClick={onClose} className="hub-has-scope hub-scope-sheet hub-has-part hub-part-close">
          {isMobileRuntime() ? <ArrowLeft aria-hidden="true" size={18} /> : <CloseIcon aria-hidden="true" size={18} />}
        </button>
      )}
    </header>
  );
}

/** Focus the built-in title (or the content, when a caller's own header has no focusable title). */
function focusTitle(content: HTMLElement) {
  const title = content.querySelector<HTMLElement>('[data-scope="sheet"][data-part="title"]');
  (title ?? content).focus({ preventScroll: true });
}

function DockedSheet({
  open,
  onClose,
  onEscape,
  title,
  description,
  header,
  labelledBy,
  footer,
  resizable = false,
  resizeLabel,
  closeLabel,
  id,
  contentProps,
  className,
  children,
  onDockedElement,
  onDockedLayout,
}: HubSheetProps) {
  const generatedId = useId();
  const titleId = `${generatedId}-title`;
  const contentRef = useRef<HTMLElement | null>(null);
  const [width, setWidth] = useState<number | null>(() => (id === undefined ? null : (sessionWidths.get(id) ?? null)));
  const [measured, setMeasured] = useState<number | null>(null);
  const drag = useRef<{ x: number; width: number; pointer: number } | null>(null);
  const attach = useCallback((element: HTMLElement | null) => {
    contentRef.current = element;
    onDockedElement?.(element);
  }, [onDockedElement]);
  useLayoutEffect(() => {
    if (contentRef.current !== null) onDockedLayout?.(contentRef.current, open);
  }, [onDockedLayout, open, width]);

  // Until the user resizes it, the column's width comes from the layout: measure it
  // for the separator's value and the first step.
  useLayoutEffect(() => {
    const element = contentRef.current;
    if (!resizable || width !== null || element === null) return;
    const measure = () => setMeasured(Math.round(element.getBoundingClientRect().width));
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [resizable, width]);

  function commitWidth(next: number) {
    const clamped = Math.min(RESIZE_MAX, Math.max(RESIZE_MIN, Math.round(next)));
    setWidth(clamped);
    if (id !== undefined) sessionWidths.set(id, clamped);
  }

  function currentWidth(): number {
    return width ?? measured ?? RESIZE_MIN;
  }

  function onHandleKeyDown(event: ReactKeyboardEvent<HTMLDivElement>) {
    const step = { ArrowLeft: RESIZE_STEP, ArrowRight: -RESIZE_STEP } as const;
    if (event.key in step) commitWidth(currentWidth() + step[event.key as keyof typeof step]);
    else if (event.key === "Home") commitWidth(RESIZE_MIN);
    else if (event.key === "End") commitWidth(RESIZE_MAX);
    else return;
    event.preventDefault();
  }

  function onHandlePointerDown(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { x: event.clientX, width: currentWidth(), pointer: event.pointerId };
  }

  function onHandlePointerMove(event: PointerEvent<HTMLDivElement>) {
    const current = drag.current;
    if (current === null || current.pointer !== event.pointerId) return;
    // The handle is on the start edge: dragging left widens the column.
    commitWidth(current.width - (event.clientX - current.x));
  }

  const style = width === null ? undefined : ({ "--hub-sheet-width": `${width}px` } as CSSProperties);
  return (
    <aside
      ref={attach}
      id={id}
      role="complementary"
      aria-labelledby={header === undefined ? titleId : labelledBy}
      aria-hidden={open ? undefined : true}
      inert={!open}
      {...anatomyProps("aside", {
"data-scope": "sheet",
"data-part": "content",
"data-presentation": "docked",
"data-state": open ? "open" : "close",
"className": className,
"style": style,
"onKeyDown": (event) => {
        // Escape belongs to the column only while focus is inside it.
        if (event.key !== "Escape" || onEscape === undefined || event.defaultPrevented) return;
        if (onEscape(event.nativeEvent)) {
          event.preventDefault();
          event.stopPropagation();
        }
      },
...(contentProps)
})}
    >
      {resizable && (
        <div
          role="separator"
          aria-orientation="vertical"
          aria-label={resizeLabel}
          aria-valuenow={Math.round(currentWidth())}
          aria-valuemin={RESIZE_MIN}
          aria-valuemax={RESIZE_MAX}
          tabIndex={0}
          data-scope="sheet"
          data-part="resize-handle"
          onKeyDown={onHandleKeyDown}
          onPointerDown={onHandlePointerDown}
          onPointerMove={onHandlePointerMove}
          onPointerUp={() => {
            drag.current = null;
          }}
          onPointerCancel={() => {
            drag.current = null;
          }} className="hub-has-scope hub-scope-sheet hub-has-part hub-part-resize-handle"
        />
      )}
      <SheetHeader
        titleId={titleId}
        title={title}
        description={description}
        header={header}
        closeLabel={closeLabel}
        onClose={onClose}
      />
      <div data-scope="sheet" data-part="body" className="hub-has-scope hub-scope-sheet hub-has-part hub-part-body">
        {children}
      </div>
      {footer !== undefined && (
        <footer data-scope="sheet" data-part="footer" className="hub-has-scope hub-scope-sheet hub-has-part hub-part-footer">
          {footer}
        </footer>
      )}
    </aside>
  );
}

function OverlaySheet(props: HubSheetProps) {
  const frameRef = useRef<HTMLDivElement | null>(null);
  const presence = useOverlayPresence(props.open, frameRef);
  if (!presence.mounted) return null;
  return <OverlaySheetLayer {...props} frameRef={frameRef} status={presence.status} />;
}

function OverlaySheetLayer({
  open,
  onClose,
  onEscape,
  inside,
  title,
  leading,
  trailing,
  description,
  header,
  labelledBy,
  footer,
  modal = false,
  width = "context",
  side = "end",
  origin = "control",
  closeLabel,
  id,
  contentProps,
  className,
  children,
  frameRef,
  status,
}: HubSheetProps & { frameRef: { current: HTMLDivElement | null }; status: "initial" | "open" | "close" }) {
  const generatedId = useId();
  const titleId = `${generatedId}-title`;
  const closing = status === "close";
  const root = useLayerRoot("sheet");
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const pressStartedOnBackdrop = useRef(false);

  // `modal` is live on the entry: the stack re-reads inertness and the trap
  // when it flips, and the tree below never changes shape.
  useLayer(true, {
    kind: "sheet",
    modal,
    closing,
    element: () => frameRef.current,
    inside: (target) => inside?.(target) ?? false,
    dismissOnOutsidePress: !modal,
    onDismiss: () => onCloseRef.current(),
    onEscape,
    // The exiting frame is inert (it drops focus); focus returns once the exit has played.
    returnFocus: true,
  });

  // React attaches refs child first: when the frame attaches the content
  // exists, the stack re-reads the modal element, the sheet grows out of the
  // control the reader pressed to open it (else, or for an `edge` sheet, it
  // slides in from its edge), and focus moves to the title (one opening).
  const fromControl = origin === "control";
  const focused = useRef(false);
  const morphFrom = useRef<DOMRect | null>(null);
  const attachFrame = useCallback(
    (frame: HTMLDivElement | null) => {
      frameRef.current = frame;
      layerStack.refresh();
      const content = frame?.querySelector<HTMLElement>('[data-scope="sheet"][data-part="content"]') ?? null;
      if (frame === null || content === null || focused.current) return;
      focused.current = true;
      const control = fromControl ? recentPress((element) => !frame.contains(element)) : null;
      if (control !== null && document.documentElement.dataset.hubMotion !== "reduced") {
        morphFrom.current = control.getBoundingClientRect();
        content.dataset.morph = "";
        playFrameMorph(content, morphFrom.current, "in");
      }
      focusTitle(content);
    },
    [frameRef, fromControl],
  );

  // An end-side sheet covers the stage's end until its exit starts.
  const cover = side === "end" && !closing ? (width === 480 ? "480" : "context") : null;
  useLayoutEffect(() => {
    if (cover === null) return undefined;
    const key = Symbol("sheet-cover");
    sheetCovers.set(key, cover);
    publishSheetCover();
    return () => {
      sheetCovers.delete(key);
      publishSheetCover();
    };
  }, [cover]);

  // A sheet that grew out of its control closes back into it.
  useLayoutEffect(() => {
    const from = morphFrom.current;
    const content = frameRef.current?.querySelector<HTMLElement>('[data-scope="sheet"][data-part="content"]') ?? null;
    if (!closing || from === null || content === null) return undefined;
    const animations = playFrameMorph(content, from, "out");
    return () => {
      for (const animation of animations) animation.cancel();
    };
  }, [closing, frameRef]);

  return (
    <FloatingPortal root={root} preserveTabOrder={!modal}>
      <div
        ref={attachFrame}
        data-scope="sheet"
        data-part="root"
        data-modal={modal ? "" : undefined}
        inert={closing || undefined} className="hub-has-scope hub-scope-sheet hub-has-part hub-part-root"
      >
        {modal && (
          <div
            data-scope="sheet"
            data-part="backdrop"
            data-status={status}
            aria-hidden="true"
            onPointerDown={(event) => {
              pressStartedOnBackdrop.current = false;
              if (event.target !== event.currentTarget) return;
              // Focus stays where it is, and a press the stack already used
              // (it closed a select or a menu over the sheet) is not a
              // backdrop press (dialog rules).
              event.preventDefault();
              pressStartedOnBackdrop.current = !layerStack.consumedPress(event.nativeEvent);
            }}
            onPointerUp={(event) => {
              const onBackdrop = pressStartedOnBackdrop.current && event.target === event.currentTarget;
              pressStartedOnBackdrop.current = false;
              if (onBackdrop && !closing) onClose();
            }} className="hub-has-scope hub-scope-sheet hub-has-part hub-part-backdrop"
          />
        )}
        <section
          id={id}
          role="dialog"
          aria-modal={modal || undefined}
          aria-labelledby={header === undefined ? titleId : labelledBy}
          {...anatomyProps("section", {
"data-scope": "sheet",
"data-part": "content",
"data-presentation": "overlay",
"data-width": width === 480 ? "480" : "context",
"data-side": side,
"data-state": open ? "open" : "closed",
"data-status": status,
"tabIndex": -1,
"className": className,
...(contentProps)
})}
        >
          <SheetHeader
            titleId={titleId}
            title={title}
            leading={leading}
            trailing={trailing}
            description={description}
            header={header}
            closeLabel={closeLabel}
            onClose={onClose}
          />
          <div data-scope="sheet" data-part="body" className="hub-has-scope hub-scope-sheet hub-has-part hub-part-body">
            {children}
          </div>
          {footer !== undefined && (
            <footer data-scope="sheet" data-part="footer" className="hub-has-scope hub-scope-sheet hub-has-part hub-part-footer">
              {footer}
            </footer>
          )}
        </section>
      </div>
    </FloatingPortal>
  );
}
