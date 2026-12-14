import { anatomyProps } from "../anatomy";
// Dialog (design-system 7.4): the one modal dialog, replacing native
// `<dialog>` and bespoke backdrops. It portals into the
// modal root of its depth (1, or 2 over another dialog), where its floating
// children stack above it; the layer stack makes everything below inert and
// routes Escape. Escape and a backdrop press (down and up on the backdrop)
// close it unless `dismissLocked`. Initial focus: `initialFocus`, then
// `[data-autofocus]`, then the first form field, then (alert dialogs) the
// least destructive action, then the content. The exiting frame is inert
// and takes no keys or presses; once the exit has played, focus returns to
// the opener, else `focusFallback`, else the route's fallback, unless
// `returnFocus` says not to (the owner moved focus elsewhere). The
// feedback slot is reserved whenever `feedback` is given (even `null`);
// toasts raised while this is the top live dialog land in it and move to the
// toast deck when the dialog closes.

import { FloatingPortal } from "@floating-ui/react";
import { ArrowLeft, Info, OctagonAlert, TriangleAlert } from "lucide-react";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import { CloseIcon, SuccessIcon } from "../icons/HubIcons";
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";

import { ModalLayerScope } from "./LayerProvider";
import { layerStack, useLayer } from "./layerStack";
import { adoptToast, registerModalFeedback, type ToastId } from "./toast";
import type { ToastOptions } from "./toastQueue";
import { useDialogDrag } from "./useDialogDrag";
import { useSheetSwipe } from "./useSheetSwipe";
import { recentPress } from "../motion/morphOrigin";
import { playMorph, useOverlayPresence } from "./useHubFloating";
import { resolveLayerRoot, useModalDepth } from "./useLayerRoot";

export type DialogSize = "sm" | "md" | "lg" | "xl";

export interface HubDialogProps {
  open: boolean;
  /** Asked to close (Escape, backdrop, close button); the owner sets `open`. */
  onClose(): void;
  title: ReactNode;
  description?: ReactNode;
  size?: DialogSize;
  /** Short single-field prompts stay compact on phones; longer forms use a page. */
  mobilePresentation?: "page" | "compact";
  /** On a phone, the header is a grip: pulling the sheet down dismisses it. */
  swipeToDismiss?: boolean;
  /** Async work in flight: Escape, the backdrop and the close button do nothing. */
  dismissLocked?: boolean;
  /** Where focus goes first (an element, or the close button); by default the order above. */
  initialFocus?: RefObject<HTMLElement | null> | "close" | "surface";
  footer?: ReactNode;
  /** The reserved status and error slot; pass `null` to reserve it empty. */
  feedback?: ReactNode;
  /** Show the header's close button (default true); a status with nothing to cancel turns it off. */
  closeButton?: boolean;
  /** Let a long title wrap instead of cutting it at a narrow width. */
  titleWrap?: boolean;
  /** Grow out of an on-screen object (an avatar into a profile), M2. */
  morphFrom?: HTMLElement | DOMRect | null;
  /** The close button's accessible name ("Close", common catalog). */
  closeLabel: string;
  /** `alertdialog` for confirmations (described by `description`). */
  role?: "dialog" | "alertdialog";
  /** Where focus returns when the opener is gone. */
  focusFallback?(): HTMLElement | null;
  /**
   * Whether focus returns once the exit has played (default true); a
   * function is read then, so an owner whose action moved focus into the
   * page (a navigation, another layer) can keep it there.
   */
  returnFocus?: boolean | (() => boolean);
  /** The title's id, for callers that name the dialog elsewhere too. */
  titleId?: string;
  /** Marks the content busy (`aria-busy`). */
  busy?: boolean;
  /** Controls in the header, between the title and the close button (the viewer's Save). */
  headerActions?: ReactNode;
  /** The header is a grip that carries the window (`useDialogDrag`); a double click resets it. */
  draggable?: boolean;
  /** Extra hooks on the content element (`data-utility-*`, `data-*`). */
  contentProps?: Record<`data-${string}`, string | undefined>;
  children?: ReactNode;
  /** `false`: a static specimen (galleries, markup tests), rendered in place, not modal. */
  portal?: boolean;
}

interface RoutedNotice {
  id: ToastId;
  options: ToastOptions;
}

const FIELD = "input:not([disabled]):not([type='hidden']), textarea:not([disabled]), [role='combobox']:not([aria-disabled='true'])";

function firstFocus(content: HTMLElement, role: "dialog" | "alertdialog"): HTMLElement {
  return (
    content.querySelector<HTMLElement>("[data-autofocus], [data-hub-initial-focus]") ??
    content.querySelector<HTMLElement>(FIELD) ??
    (role === "alertdialog" ? content.querySelector<HTMLElement>("[data-least-destructive]") : null) ??
    content
  );
}

const TONE_ICON = {
  info: Info,
  positive: SuccessIcon,
  warning: TriangleAlert,
  danger: OctagonAlert,
  progress: Info,
} as const;

/** Whether a closing dialog returns focus, read once its exit has played (`returnFocus`, default true). */
export function dialogReturnsFocus(wanted: HubDialogProps["returnFocus"]): boolean {
  return typeof wanted === "function" ? wanted() : wanted !== false;
}

export function HubDialog(props: HubDialogProps) {
  const { open, portal = true } = props;
  const frameRef = useRef<HTMLDivElement | null>(null);
  const contentRef = useRef<HTMLElement | null>(null);
  // The backdrop and surface own the exit. A spinner or looping preview
  // inside the dialog must never keep an invisible modal in the stack.
  const exit = useCallback(() => {
    const backdrop = frameRef.current?.querySelector<HTMLElement>(':scope > [data-part="backdrop"]');
    return [...(backdrop?.getAnimations() ?? []), ...(contentRef.current?.getAnimations() ?? [])];
  }, []);
  const presence = useOverlayPresence(open && portal, frameRef, true, exit);
  if (!portal) return open ? <DialogSurface {...props} contentRef={contentRef} depth={0} status="open" /> : null;
  if (!presence.mounted) return null;
  return <PortaledDialog {...props} frameRef={frameRef} contentRef={contentRef} status={presence.status} />;
}

function PortaledDialog(
  props: HubDialogProps & {
    frameRef: RefObject<HTMLDivElement | null>;
    contentRef: RefObject<HTMLElement | null>;
    status: "initial" | "open" | "close";
  },
) {
  const { onClose, dismissLocked = false, frameRef, contentRef, focusFallback, returnFocus = true, status } = props;
  const closing = status === "close";
  const outer = useModalDepth();
  // The depth is fixed for one opening: one above the enclosing dialog or the stack's top modal.
  const [depth] = useState<1 | 2>(() => (Math.max(outer, layerStack.modalDepth()) >= 1 ? 2 : 1));
  const lockedRef = useRef(dismissLocked);
  lockedRef.current = dismissLocked;
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const focusFallbackRef = useRef(focusFallback);
  focusFallbackRef.current = focusFallback;
  const returnFocusRef = useRef(returnFocus);
  returnFocusRef.current = returnFocus;

  // Registered until the exit has played, so a waiting experience switch
  // starts only after it (design-system 2.10); while the exit plays the entry
  // is `closing`: keys, presses and inertness pass to the layer below, and
  // the inert frame drops focus, so a repeated key reaches nothing. Focus
  // returns once the exit has played.
  useLayer(true, {
    kind: "dialog",
    alert: props.role === "alertdialog",
    modal: true,
    closing,
    element: () => frameRef.current,
    locked: () => lockedRef.current,
    onDismiss: () => {
      if (!lockedRef.current) onCloseRef.current();
    },
    returnFocus: () => dialogReturnsFocus(returnFocusRef.current),
    focusFallback: () => focusFallbackRef.current?.() ?? null,
  });

  // React attaches refs child first, so when the frame attaches the content
  // exists: the stack re-reads the modal element (inertness), the morph plays
  // and initial focus moves (one opening). Tab stays inside through the
  // stack's trap.
  const opened = useRef(false);
  const entry = useRef<Animation | null>(null);
  useLayoutEffect(() => {
    if (closing) entry.current?.cancel();
  }, [closing]);
  const propsRef = useRef(props);
  propsRef.current = props;
  const attachFrame = useCallback(
    (frame: HTMLDivElement | null) => {
      frameRef.current = frame;
      const content = contentRef.current;
      // The layer's own cleanup releases inertness. Ref replay or replacement
      // alone must not unlock and immediately re-lock the entire app tree.
      if (frame === null) return;
      if (content === null || opened.current) { layerStack.refresh(); return; }
      opened.current = true;
      const { morphFrom, initialFocus, role } = propsRef.current;
      // Read the real, recent trigger during commit, before the modal makes its page inert.
      const origin = morphFrom === undefined ? recentPress(element => !frame.contains(element)) : morphFrom;
      const box = origin instanceof Element ? origin.getBoundingClientRect() : origin;
      layerStack.refresh();
      if (box) {
        // Measure and animate the natural dialog, without a simultaneous CSS entrance.
        content.dataset.morphEntry = "";
        const animation = playMorph(content, box);
        entry.current = animation;
        const release = () => {
          delete content.dataset.morphEntry;
          entry.current = null;
        };
        if (animation) void animation.finished.then(release, release);
        else release();
      }
      const requested =
        initialFocus === "surface" ? content : initialFocus === "close"
          ? content.querySelector<HTMLElement>('[data-scope="dialog"][data-part="close"]')
          : (initialFocus?.current ?? null);
      const target = requested ?? (isMobileRuntime() ? content : firstFocus(content, role ?? "dialog"));
      const options: FocusOptions & { focusVisible?: boolean } = { preventScroll: true, ...(isMobileRuntime() ? { focusVisible: false } : {}) };
      target.focus(options);
    },
    [contentRef, frameRef],
  );

  const root = resolveLayerRoot({ modalDepth: 0, roots: null }, depth === 2 ? "modal-2" : "modal-1");
  return (
    <FloatingPortal root={root} preserveTabOrder={false}>
      <ModalLayerScope depth={depth}>
        <div ref={attachFrame} data-scope="dialog" data-part="root" data-depth={depth} inert={closing || undefined} className="hub-has-scope hub-scope-dialog hub-has-part hub-part-root">
          <div data-scope="dialog" data-part="backdrop" data-status={status} data-depth={depth} aria-hidden="true" className="hub-has-scope hub-scope-dialog hub-has-part hub-part-backdrop" />
          <DialogSurface {...props} depth={depth} />
        </div>
      </ModalLayerScope>
    </FloatingPortal>
  );
}

function DialogSurface({
  onClose,
  title,
  description,
  size = "md",
  mobilePresentation = size === "lg" || size === "xl" ? "page" : "compact",
  swipeToDismiss = false,
  dismissLocked = false,
  footer,
  feedback,
  closeLabel,
  role = "dialog",
  titleId,
  busy = false,
  headerActions,
  closeButton = true,
  titleWrap = false,
  draggable = false,
  contentProps,
  children,
  contentRef,
  depth,
  status,
  portal = true,
}: HubDialogProps & {
  contentRef: RefObject<HTMLElement | null>;
  depth: 0 | 1 | 2;
  status: "initial" | "open" | "close";
}) {
  const generatedId = useId();
  const drag = useDialogDrag(draggable && portal, contentRef);
  const headingId = titleId ?? `${generatedId}-title`;
  const descriptionId = `${generatedId}-description`;
  const pressStartedOnBackdrop = useRef(false);
  const [routed, setRoutedState] = useState<readonly RoutedNotice[]>([]);
  const routedRef = useRef<readonly RoutedNotice[]>([]);
  const statusRef = useRef(status);
  statusRef.current = status;
  const staticSpecimen = !portal;
  const closing = status === "close";
  const sheetSwipeEnabled = swipeToDismiss && portal && isMobileRuntime();
  const sheetSwipe = useSheetSwipe(sheetSwipeEnabled, contentRef, onClose, dismissLocked || closing);

  function setRouted(next: (current: readonly RoutedNotice[]) => readonly RoutedNotice[]) {
    routedRef.current = next(routedRef.current);
    setRoutedState(routedRef.current);
  }

  // Toasts raised while this is the top live dialog go to its feedback slot.
  useEffect(() => {
    if (staticSpecimen || feedback === undefined) return;
    return registerModalFeedback({
      isLive: () => statusRef.current !== "close",
      show: (id, options) => setRouted((current) => [...current.filter((notice) => notice.id !== id), { id, options }]),
      update: (id, patch) =>
        setRouted((current) =>
          current.map((notice) => (notice.id === id ? { id, options: { ...notice.options, ...patch } } : notice)),
        ),
      dismiss: (id) => setRouted((current) => current.filter((notice) => notice.id !== id)),
    });
  }, [feedback === undefined, staticSpecimen]);

  // A closing dialog hands every notice still in its slot to the toast deck,
  // so "toast, then close" and "close, then toast" both reach the user.
  useLayoutEffect(() => {
    if (!closing || routedRef.current.length === 0) return;
    for (const notice of routedRef.current) adoptToast(notice.id, notice.options);
    setRouted(() => []);
  }, [closing, routed]);
  // A dialog whose owner unmounts it at once (a Utility Layer modal its operation closed) plays no
  // exit: its notices reach the deck as it goes (0.0.1 test #117, the friend request's toast).
  useLayoutEffect(() => () => {
    for (const notice of routedRef.current) adoptToast(notice.id, notice.options);
    routedRef.current = [];
  }, []);

  return (
    <div
      data-scope="dialog"
      data-part="positioner"
      data-depth={depth}
      data-static={staticSpecimen ? "" : undefined}
      onPointerDown={(event) => {
        pressStartedOnBackdrop.current = false;
        if (event.target !== event.currentTarget) return;
        // Focus stays where it is (a press on the scrim never drops it to body).
        event.preventDefault();
        // A press the stack already used (it closed a select or a menu open
        // over the dialog) is not a backdrop press.
        pressStartedOnBackdrop.current = !layerStack.consumedPress(event.nativeEvent);
      }}
      onPointerUp={(event) => {
        const onBackdrop = pressStartedOnBackdrop.current && event.target === event.currentTarget;
        pressStartedOnBackdrop.current = false;
        if (onBackdrop && !dismissLocked && !staticSpecimen && !closing) onClose();
      }} className="hub-has-scope hub-scope-dialog hub-has-part hub-part-positioner"
    >
      <section
        ref={contentRef}
        role={role}
        aria-modal={staticSpecimen ? undefined : true}
        aria-labelledby={headingId}
        aria-describedby={description === undefined ? undefined : descriptionId}
        aria-busy={busy || undefined}
        tabIndex={-1}
        {...anatomyProps("section", {
"data-scope": "dialog",
"data-part": "content",
"data-size": size,
"data-mobile-presentation": mobilePresentation,
"data-role": role,
"data-state": "open",
"data-status": status,
"data-busy": busy ? "" : undefined,
"data-draggable": draggable ? "" : undefined,
"data-sheet-swipe": sheetSwipeEnabled ? "" : undefined,
...(contentProps)
})}
      >
        <header
          {...anatomyProps("header", {
"data-scope": "dialog",
"data-part": "header",
"data-draggable": draggable ? "" : undefined,
...((draggable && portal ? drag : undefined)),
...(sheetSwipeEnabled ? sheetSwipe : undefined)
})}
        >
          <div data-scope="dialog" data-part="heading" className="hub-has-scope hub-scope-dialog hub-has-part hub-part-heading">
            <h2 id={headingId} data-scope="dialog" data-part="title" data-wrap={titleWrap ? "" : undefined} className="hub-has-scope hub-scope-dialog hub-has-part hub-part-title">
              {title}
            </h2>
            {description !== undefined && (
              <div id={descriptionId} data-scope="dialog" data-part="description" className="hub-has-scope hub-scope-dialog hub-has-part hub-part-description">
                {description}
              </div>
            )}
          </div>
          {headerActions !== undefined && (
            <div data-scope="dialog" data-part="header-actions" className="hub-has-scope hub-scope-dialog hub-has-part hub-part-header-actions">
              {headerActions}
            </div>
          )}
          {closeButton && (
          <button
            type="button"
            aria-label={closeLabel}
            aria-disabled={dismissLocked || undefined}
            data-scope="dialog"
            data-part="close"
            data-disabled={dismissLocked ? "" : undefined}
            onClick={() => {
              if (!dismissLocked && !staticSpecimen && !closing) onClose();
            }} className="hub-has-scope hub-scope-dialog hub-has-part hub-part-close"
          >
            {isMobileRuntime() && mobilePresentation === "page" ? <ArrowLeft aria-hidden="true" size={18} /> : <CloseIcon aria-hidden="true" size={18} />}
          </button>
          )}
        </header>
        <div data-scope="dialog" data-part="body" className="hub-has-scope hub-scope-dialog hub-has-part hub-part-body">
          {children}
        </div>
        {feedback !== undefined && (
          <div data-scope="dialog" data-part="feedback" role="status" aria-live="polite" className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback">
            {feedback}
            {routed.map(({ id, options }) => {
              const Icon = TONE_ICON[options.tone];
              return (
                <p key={id} data-scope="dialog" data-part="feedback-notice" data-tone={options.tone} className="hub-has-scope hub-scope-dialog hub-has-part hub-part-feedback-notice">
                  <Icon aria-hidden="true" size={16} />
                  <span>
                    <strong>{options.title}</strong>
                    {options.description !== undefined && <span> {options.description}</span>}
                  </span>
                </p>
              );
            })}
          </div>
        )}
        {footer !== undefined && (
          <footer data-scope="dialog" data-part="footer" className="hub-has-scope hub-scope-dialog hub-has-part hub-part-footer">
            {footer}
          </footer>
        )}
      </section>
    </div>
  );
}
