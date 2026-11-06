// The app-wide truncation tooltip (UI polish pass, 2026-10-22): one-line parts never wrap, so a
// name, label or title longer than its box ends in an ellipsis, and this host shows its full
// text in a truncation tooltip on mouse hover (after the tooltip delay) or keyboard focus. One
// delegated listener covers every clipped run (`text-overflow: ellipsis` or a line clamp)
// without a wrapper per call site; an anchor with its own `HubTooltip` (`data-tooltip`) keeps
// it. The root carries `data-truncation-tooltips` so capture.mjs's `--wrap-report` knows cut
// text can be read in full.

import { FloatingPortal } from "@floating-ui/react";
import { useEffect, useRef, useState } from "react";

import { TOOLTIP_CLOSE_DELAY_MS, TOOLTIP_OPEN_DELAY_MS } from "../primitive/HubTooltip";
import { useLayer } from "./layerStack";
import { useHubFloating } from "./useHubFloating";
import { useLayerRoot } from "./useLayerRoot";

/** How far up from the hovered node a clipped run is looked for. */
const CLIP_SEARCH_DEPTH = 3;
/** How far up an anchor's own tooltip (`data-tooltip`) is honored, as the wrap report does. */
const OWN_TOOLTIP_DEPTH = 8;
/** A focused element with more descendants than this is a region, not a control. */
const MAX_FOCUS_DESCENDANTS = 40;

function isClipped(element: HTMLElement): boolean {
  const style = getComputedStyle(element);
  if (style.textOverflow === "ellipsis" && element.scrollWidth > element.clientWidth + 0.5) return true;
  const clamp = style.webkitLineClamp;
  return clamp !== "none" && clamp !== "" && element.scrollHeight > element.clientHeight + 1;
}

function ownTooltip(element: HTMLElement): boolean {
  let node: HTMLElement | null = element;
  for (let hops = 0; node !== null && hops < OWN_TOOLTIP_DEPTH; hops += 1) {
    if (node.hasAttribute("data-tooltip")) return true;
    node = node.parentElement;
  }
  return false;
}

/** The clipped run at or just above `node`, unless it already has a tooltip of its own. */
function clippedRunFrom(node: EventTarget | null): HTMLElement | null {
  let element = node instanceof HTMLElement ? node : null;
  for (let hops = 0; element !== null && hops <= CLIP_SEARCH_DEPTH; hops += 1) {
    if (isClipped(element)) return ownTooltip(element) ? null : element;
    element = element.parentElement;
  }
  return null;
}

/** A focused control's first clipped run: its own text, or a descendant's. */
function clippedRunWithin(control: HTMLElement): HTMLElement | null {
  const descendants = control.querySelectorAll<HTMLElement>("*");
  // A focused region (a timeline, a list) is not one control: only its own text counts.
  const candidates = descendants.length > MAX_FOCUS_DESCENDANTS ? [control] : [control, ...descendants];
  for (const element of candidates) {
    if (isClipped(element)) return ownTooltip(element) ? null : element;
  }
  return null;
}

/**
 * Runs `read` after `ms`, just past the paint of the frame then in flight: its layout is done, so
 * the read forces none (a pointer resting while a page or a panel moves in is the common case).
 */
function readAfter(ms: number, read: () => void): () => void {
  let frame = 0;
  let timer = window.setTimeout(() => {
    frame = requestAnimationFrame(() => {
      timer = window.setTimeout(read, 0);
    });
  }, ms);
  return () => {
    window.clearTimeout(timer);
    cancelAnimationFrame(frame);
  };
}

function fullText(element: HTMLElement): string {
  return (element.textContent ?? "").replace(/\s+/gu, " ").trim();
}

export function TruncationTooltipHost() {
  const [run, setRun] = useState<HTMLElement | null>(null);
  // Kept after close, so the tooltip's exit plays with its text.
  const [text, setText] = useState("");
  const shown = useRef<HTMLElement | null>(null);
  const pending = useRef<(() => void) | null>(null);
  const root = useLayerRoot("tooltip");
  const floating = useHubFloating("tooltip", {
    open: run !== null,
    onOpenChange: (open) => {
      if (!open) setRun(null);
    },
  });
  const setReference = floating.refs.setReference;
  const surface = floating.refs.floating;

  useLayer(run !== null, {
    kind: "tooltip",
    transient: true,
    element: () => floating.refs.floating.current,
    onDismiss: () => setRun(null),
  });

  useEffect(() => {
    shown.current = run;
    if (run !== null) {
      setReference(run);
      setText(fullText(run));
    }
  }, [run, setReference]);

  useEffect(() => {
    const clearTimer = () => {
      pending.current?.();
      pending.current = null;
    };
    // The clipped run is measured once the pointer rests, never per `pointerover`: content
    // scrolling under a still pointer fires those by the dozen, and each measure reads layout.
    const settleLater = (target: EventTarget | null, ms: number) => {
      clearTimer();
      pending.current = readAfter(ms, () => {
        pending.current = null;
        setRun(clippedRunFrom(target));
      });
    };
    const onPointerOver = (event: PointerEvent) => {
      if (event.pointerType !== "mouse") return;
      // The pointer may rest on the tooltip itself (WCAG 1.4.13).
      if (event.target instanceof Node && surface.current?.contains(event.target) === true) {
        clearTimer();
        return;
      }
      const delay = shown.current === null ? TOOLTIP_OPEN_DELAY_MS : TOOLTIP_CLOSE_DELAY_MS;
      settleLater(event.target, delay);
    };
    const onPointerOut = (event: PointerEvent) => {
      if (event.relatedTarget === null) settleLater(null, TOOLTIP_CLOSE_DELAY_MS);
    };
    const onFocusIn = (event: FocusEvent) => {
      const target = event.target;
      if (!(target instanceof HTMLElement) || !target.matches(":focus-visible")) return;
      clearTimer();
      setRun(clippedRunWithin(target));
    };
    const close = () => {
      clearTimer();
      setRun(null);
    };
    document.documentElement.setAttribute("data-truncation-tooltips", "");
    document.addEventListener("pointerover", onPointerOver, { passive: true });
    document.addEventListener("pointerout", onPointerOut, { passive: true });
    document.addEventListener("pointerdown", close, { capture: true, passive: true });
    document.addEventListener("focusin", onFocusIn);
    document.addEventListener("focusout", close);
    window.addEventListener("blur", close);
    return () => {
      clearTimer();
      document.documentElement.removeAttribute("data-truncation-tooltips");
      document.removeEventListener("pointerover", onPointerOver);
      document.removeEventListener("pointerout", onPointerOut);
      document.removeEventListener("pointerdown", close, { capture: true });
      document.removeEventListener("focusin", onFocusIn);
      document.removeEventListener("focusout", close);
      window.removeEventListener("blur", close);
    };
  }, [surface]);

  if (!floating.mounted) return null;
  return (
    <FloatingPortal root={root}>
      <div
        {...floating.positionerProps}
        data-scope="tooltip"
        data-part="positioner"
        className="hub-has-scope hub-scope-tooltip hub-has-part hub-part-positioner"
      >
        <div
          role="tooltip"
          aria-hidden="true"
          data-scope="tooltip"
          data-part="content"
          data-kind="truncation"
          data-status={floating.status}
          data-side={floating.side}
          className="hub-has-scope hub-scope-tooltip hub-has-part hub-part-content"
        >
          <span data-scope="tooltip" data-part="label" className="hub-has-scope hub-scope-tooltip hub-has-part hub-part-label">
            {text}
          </span>
        </div>
      </div>
    </FloatingPortal>
  );
}
