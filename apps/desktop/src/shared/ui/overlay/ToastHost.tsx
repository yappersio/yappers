// The toast viewport (design-system 7.6): one region in the toast layer, in
// the stage's bottom-end corner (`setToastAnchor`). At most three toasts
// show, newest nearest the edge; collapsed, the newest shows fully and two
// stand behind it, and hover or focus expands the deck from heights measured
// once per toast (transforms only). F8 focuses the newest toast, Escape
// dismisses the focused one, a swipe right dismisses; toasts never steal
// focus. They are read out through the app's live region (`toast.ts`), not
// as live regions of their own. Timers pause while the pointer or focus is in the deck, the window
// is hidden or blurred, or a modal is open.

import { FloatingPortal } from "@floating-ui/react";
import { Info, OctagonAlert, TriangleAlert } from "lucide-react";
import { BusyIcon, CloseIcon, SuccessIcon } from "../icons/HubIcons";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type PointerEvent,
} from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import { promoteForGesture } from "../motion/promote";
import {
  dismissToastByUser,
  finishToastExit,
  setToastPause,
  toastStore,
} from "./toast";
import { deckTransform, visibleToasts, type ToastRecord, type ToastTone } from "./toastQueue";
import { useLayerRoot } from "./useLayerRoot";
import { HubTooltip } from "../primitive/HubTooltip";

/** A swipe dismisses past this share of the toast's width or this speed (logic thresholds). */
const SWIPE_DISTANCE_SHARE = 0.4;
const SWIPE_VELOCITY_PX_PER_MS = 0.6;
/** The expanded deck collapses this long after the pointer leaves, so crossing a gap never collapses it. */
const DECK_LEAVE_DELAY_MS = 150;

const TONE_ICON: Record<ToastTone, typeof Info> = {
  info: Info,
  positive: SuccessIcon,
  warning: TriangleAlert,
  danger: OctagonAlert,
  progress: BusyIcon,
};

export function ToastHost({ portal = true }: { portal?: boolean }) {
  const { messages } = useI18n();
  const deck = useSyncExternalStore(toastStore.subscribe, toastStore.getState, toastStore.getState);
  const root = useLayerRoot("toast");
  const [expanded, setExpanded] = useState(false);
  const [heights, setHeights] = useState<ReadonlyMap<string, number>>(() => new Map());
  const viewportRef = useRef<HTMLElement | null>(null);
  const leaveTimer = useRef<number | null>(null);
  /** Where focus was before F8 moved it into the deck. */
  const beforeDeck = useRef<HTMLElement | null>(null);
  const shown = visibleToasts(deck);
  const any = shown.length > 0;

  // Hidden or blurred windows pause the deck; listeners only while toasts exist.
  useEffect(() => {
    if (!any) return;
    const visibility = () => setToastPause("hidden", document.visibilityState === "hidden");
    const blur = () => setToastPause("blur", true);
    const focus = () => setToastPause("blur", false);
    visibility();
    setToastPause("blur", !document.hasFocus());
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("blur", blur);
    window.addEventListener("focus", focus);
    return () => {
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("blur", blur);
      window.removeEventListener("focus", focus);
      setToastPause("hidden", false);
      setToastPause("blur", false);
    };
  }, [any]);

  // F8 focuses the newest toast (design-system 8.4).
  useEffect(() => {
    if (!any) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "F8" || event.ctrlKey || event.altKey || event.metaKey || event.shiftKey) return;
      const roots = viewportRef.current?.querySelectorAll<HTMLElement>('[data-scope="toast"][data-part="root"]');
      const newest = roots?.[roots.length - 1];
      if (newest === undefined) return;
      event.preventDefault();
      const active = document.activeElement;
      if (active instanceof HTMLElement && !viewportRef.current?.contains(active)) beforeDeck.current = active;
      newest.focus();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [any]);

  useEffect(
    () => () => {
      if (leaveTimer.current !== null) window.clearTimeout(leaveTimer.current);
    },
    [],
  );

  /** Escape on a focused toast: it leaves, and focus goes to the next toast, else back where it was. */
  function dismissFocused(id: string) {
    const others = [
      ...(viewportRef.current?.querySelectorAll<HTMLElement>('[data-scope="toast"][data-part="root"]') ?? []),
    ].filter((root) => root.getAttribute("aria-labelledby") !== `${id}-title` && root.dataset.status !== "close");
    dismissToastByUser(id);
    const next = others.at(-1);
    if (next !== undefined) next.focus();
    else if (beforeDeck.current?.isConnected === true) beforeDeck.current.focus();
  }

  const measured = shown.map((record) => heights.get(record.id) ?? 0);
  const viewport = (
    <section
      ref={viewportRef}
      role="region"
      aria-label={messages.common.notifications}
      data-scope="toast"
      data-part="viewport"
      data-expanded={expanded ? "" : undefined}
      data-static={portal ? undefined : ""}
      onPointerEnter={(event) => {
        if (event.pointerType !== "mouse") return;
        if (leaveTimer.current !== null) window.clearTimeout(leaveTimer.current);
        leaveTimer.current = null;
        setExpanded(true);
        setToastPause("hover", true);
      }}
      onPointerLeave={(event) => {
        if (event.pointerType !== "mouse") return;
        leaveTimer.current = window.setTimeout(() => {
          leaveTimer.current = null;
          setExpanded(false);
          setToastPause("hover", false);
        }, DECK_LEAVE_DELAY_MS);
      }}
      onFocus={() => {
        setExpanded(true);
        setToastPause("focus", true);
      }}
      onBlur={(event) => {
        if (event.currentTarget.contains(event.relatedTarget as Node | null)) return;
        setExpanded(false);
        setToastPause("focus", false);
      }}
      className="hub-has-scope hub-scope-toast hub-has-part hub-part-viewport"
    >
      {/* Oldest first in the DOM, so the newest paints on top of the deck. */}
      {shown
        .map((record, index) => ({ record, index }))
        .reverse()
        .map(({ record, index }) => (
          <ToastItem
            key={record.id}
            record={record}
            transform={deckTransform(index, expanded, measured)}
            behind={!expanded && index > 0}
            closeLabel={messages.feedback.close}
            countLabel={messages.common.toastCount(record.count)}
            onEscape={() => dismissFocused(record.id)}
            onMeasure={(height) =>
              setHeights((current) => (current.get(record.id) === height ? current : new Map(current).set(record.id, height)))
            }
          />
        ))}
    </section>
  );

  if (!portal) return viewport;
  return <FloatingPortal root={root}>{viewport}</FloatingPortal>;
}

function ToastItem({
  record,
  transform,
  behind,
  closeLabel,
  countLabel,
  onMeasure,
  onEscape,
}: {
  record: ToastRecord;
  transform: { y: number; scale: number };
  behind: boolean;
  closeLabel: string;
  countLabel: string;
  onMeasure(height: number): void;
  onEscape(): void;
}) {
  const { options } = record;
  const ref = useRef<HTMLDivElement | null>(null);
  const [status, setStatus] = useState<"initial" | "open" | "close">("initial");
  const drag = useRef<{ x: number; t: number; release: () => void; id: number } | null>(null);
  const Icon = TONE_ICON[options.tone];

  // Heights are measured once per toast, before its first paint.
  useLayoutEffect(() => {
    if (ref.current !== null) onMeasure(ref.current.offsetHeight);
  }, []);

  useEffect(() => {
    if (record.closing) return;
    const frame = requestAnimationFrame(() => setStatus("open"));
    return () => cancelAnimationFrame(frame);
  }, [record.closing]);

  // The exit plays, then the store drops the toast.
  useLayoutEffect(() => {
    if (!record.closing) return;
    setStatus("close");
  }, [record.closing]);
  useEffect(() => {
    if (status !== "close") return;
    const element = ref.current;
    const animations = element?.getAnimations() ?? [];
    let live = true;
    void Promise.allSettled(animations.map((animation) => animation.finished)).then(() => {
      if (live) finishToastExit(record.id);
    });
    return () => {
      live = false;
    };
  }, [record.id, status]);

  function onPointerDown(event: PointerEvent<HTMLDivElement>) {
    if (event.button !== 0 || (event.target as HTMLElement).closest("button, [data-selectable]") !== null) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = {
      x: event.clientX,
      t: event.timeStamp,
      release: promoteForGesture(event.currentTarget),
      id: event.pointerId,
    };
  }

  /** The drag writes one custom property on this toast through CSSOM: no React commit per move. */
  function setDrag(element: HTMLElement, x: number) {
    element.style.setProperty("--hub-toast-drag", `${x}px`);
    if (x > 0) element.dataset.dragging = "";
    else delete element.dataset.dragging;
  }

  function onPointerMove(event: PointerEvent<HTMLDivElement>) {
    const current = drag.current;
    if (current === null || current.id !== event.pointerId) return;
    setDrag(event.currentTarget, Math.max(0, event.clientX - current.x));
  }

  function endDrag(event: PointerEvent<HTMLDivElement>) {
    const current = drag.current;
    if (current === null || current.id !== event.pointerId) return;
    drag.current = null;
    current.release();
    const distance = Math.max(0, event.clientX - current.x);
    const velocity = distance / Math.max(1, event.timeStamp - current.t);
    const width = event.currentTarget.offsetWidth;
    if (distance > width * SWIPE_DISTANCE_SHARE || velocity > SWIPE_VELOCITY_PX_PER_MS) {
      dismissToastByUser(record.id);
    } else {
      setDrag(event.currentTarget, 0);
    }
  }

  const style = {
    "--hub-toast-y": `${transform.y}px`,
    "--hub-toast-scale": `${transform.scale}`,
  } as CSSProperties;

  return (
    <div
      ref={ref}
      role="group"
      aria-labelledby={`${record.id}-title`}
      tabIndex={-1}
      inert={behind || undefined}
      data-scope="toast"
      data-part="root"
      data-tone={options.tone}
      data-status={status}
      data-behind={behind ? "" : undefined}
      style={style}
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        event.preventDefault();
        onEscape();
      }}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      className="hub-has-scope hub-scope-toast hub-has-part hub-part-root"
    >
      <span data-scope="toast" data-part="icon" aria-hidden="true"
        className="hub-has-scope hub-scope-toast hub-has-part hub-part-icon"
      >
        <Icon size={18} />
      </span>
      <div data-scope="toast" data-part="text" data-selectable=""
        className="hub-has-scope hub-scope-toast hub-has-part hub-part-text"
      >
        <HubTooltip kind="truncation" content={options.title}>
        <p id={`${record.id}-title`} data-scope="toast" data-part="title"
          className="hub-has-scope hub-scope-toast hub-has-part hub-part-title"
        >
          {options.title}
          {record.count > 1 && (
            <span data-scope="toast" data-part="count" data-numeric=""
              className="hub-has-scope hub-scope-toast hub-has-part hub-part-count"
            >
              {countLabel}
            </span>
          )}
        </p>
        </HubTooltip>
        {options.description !== undefined && (
          <p data-scope="toast" data-part="description"
            className="hub-has-scope hub-scope-toast hub-has-part hub-part-description"
          >
            {options.description}
          </p>
        )}
      </div>
      {options.action !== undefined && (
        <button type="button" data-scope="toast" data-part="action"
          aria-busy={options.action.busy || undefined}
          aria-disabled={options.action.busy || undefined}
          onClick={(event) => {
            if (options.action?.busy) {
              event.preventDefault();
              return;
            }
            options.action?.onAction();
          }}
          onKeyDown={(event) => {
            if (options.action?.busy && (event.key === "Enter" || event.key === " ")) {
              event.preventDefault();
              event.stopPropagation();
            }
          }}
          onKeyUp={(event) => {
            if (options.action?.busy && (event.key === "Enter" || event.key === " ")) {
              event.preventDefault();
            }
          }}
          className="hub-has-scope hub-scope-toast hub-has-part hub-part-action"
        >
          {options.action.label}
        </button>
      )}
      <button
        type="button"
        aria-label={closeLabel}
        data-scope="toast"
        data-part="close"
        onClick={() => dismissToastByUser(record.id)}
        className="hub-has-scope hub-scope-toast hub-has-part hub-part-close"
      >
        <CloseIcon aria-hidden="true" size={16} />
      </button>
      {options.tone === "progress" && <span data-scope="toast" data-part="progress" aria-hidden="true"
        className="hub-has-scope hub-scope-toast hub-has-part hub-part-progress"
      />}
    </div>
  );
}
