// The two first-run hints beside the dock (decision 2026-11-27): a soft pulsing
// ring on the create-Space tile and the People entry, and one small
// benefit-first card while either is hovered or focused. The ring is drawn by
// CSS outside the layout; this component owns the card, its placement and the
// stop flag the first press sets. Nothing else ever pulses.

import { FloatingPortal, type Placement } from "@floating-ui/react";
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";

import { useHubFloating } from "../../../shared/ui/overlay/useHubFloating";
import { useLayer } from "../../../shared/ui/overlay/layerStack";
import { useLayerRoot } from "../../../shared/ui/overlay/useLayerRoot";

import type { FirstRunHintKind } from "./useFirstRun";
import { firstRunPreferencesStore } from "./firstRunPreferences";
import { useFirstRunHintText, useFirstRunPulse } from "./useFirstRun";

/** Hover time before a hint opens, and the grace after the pointer leaves. */
export const FIRST_RUN_HINT_OPEN_DELAY_MS = 500;
export const FIRST_RUN_HINT_CLOSE_DELAY_MS = 120;

const PLACEMENTS: readonly Placement[] = [
  "bottom-start",
  "bottom",
  "bottom-end",
  "top-start",
  "top",
  "top-end",
  "right-start",
  "right",
  "right-end",
  "left-start",
  "left",
  "left-end",
];

function hintKind(element: Element): FirstRunHintKind | null {
  const value = element.closest<HTMLElement>("[data-first-run-hint]")?.dataset.firstRunHint;
  return value === "spaces" || value === "friends" ? value : null;
}

function placementOf(element: HTMLElement): Placement {
  const value = element.dataset.firstRunPlacement;
  return (PLACEMENTS.find((placement) => placement === value) ?? "bottom-start") as Placement;
}

interface ActiveHint {
  kind: FirstRunHintKind;
  element: HTMLElement;
}

/**
 * The shell's one pair of first-run hints. It listens on the document so the
 * dock's seven skins need only carry the `data-first-run-hint` attribute; the
 * card is portaled into the floating layer and Escape closes it through the
 * layer stack.
 */
export function FirstRunHintHost({ accountId }: { accountId: string }) {
  const spacesPulse = useFirstRunPulse("spaces", accountId);
  const friendsPulse = useFirstRunPulse("friends", accountId);
  const spacesText = useFirstRunHintText("spaces");
  const friendsText = useFirstRunHintText("friends");
  const [active, setActive] = useState<ActiveHint | null>(null);
  const activeRef = useRef(active);
  activeRef.current = active;
  const timer = useRef<number | null>(null);
  const surface = useRef<HTMLElement | null>(null);
  const hintId = useId();
  const root = useLayerRoot("floating");

  const enabled = useCallback(
    (kind: FirstRunHintKind) => (kind === "spaces" ? spacesPulse : friendsPulse),
    [friendsPulse, spacesPulse],
  );

  const clearTimer = useCallback(() => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = null;
  }, []);

  const close = useCallback(() => {
    clearTimer();
    setActive(null);
  }, [clearTimer]);

  const open = useCallback((kind: FirstRunHintKind, element: HTMLElement) => {
    clearTimer();
    setActive((current) =>
      current?.kind === kind && current.element === element ? current : { kind, element });
  }, [clearTimer]);

  const floating = useHubFloating("hover-card", {
    open: active !== null,
    placement: active === null ? "bottom-start" : placementOf(active.element),
    onOpenChange: (next) => {
      if (!next) close();
    },
  });

  useLayoutEffect(() => {
    floating.refs.setReference(active?.element ?? null);
  }, [active, floating.refs]);

  useLayer(active !== null, {
    kind: "hover-card",
    element: () => floating.refs.floating.current,
    onDismiss: close,
    returnFocus: () => false,
  });

  // The open card is the anchor's description, so a screen reader hears it on focus too.
  useEffect(() => {
    if (active === null) return undefined;
    const element = active.element;
    const previous = element.getAttribute("aria-describedby");
    element.setAttribute(
      "aria-describedby",
      previous === null ? hintId : `${previous} ${hintId}`,
    );
    return () => {
      if (previous === null) element.removeAttribute("aria-describedby");
      else element.setAttribute("aria-describedby", previous);
    };
  }, [active, hintId]);

  useEffect(() => {
    if (!spacesPulse && !friendsPulse) {
      close();
      return undefined;
    }
    const pointerOver = (event: PointerEvent) => {
      if (event.pointerType !== "mouse") return;
      const target = event.target;
      if (!(target instanceof Element)) return;
      const element = target.closest<HTMLElement>("[data-first-run-hint]");
      const kind = element === null ? null : hintKind(element);
      if (element === null || kind === null || !enabled(kind)) return;
      clearTimer();
      if (activeRef.current !== null) {
        open(kind, element);
        return;
      }
      timer.current = window.setTimeout(() => open(kind, element), FIRST_RUN_HINT_OPEN_DELAY_MS);
    };
    const pointerOut = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Element)) return;
      const element = target.closest<HTMLElement>("[data-first-run-hint]");
      if (element === null) return;
      const related = event.relatedTarget;
      if (related instanceof Node && (element.contains(related) ||
        (surface.current !== null && surface.current.contains(related)))) {
        return;
      }
      clearTimer();
      if (activeRef.current !== null) {
        timer.current = window.setTimeout(close, FIRST_RUN_HINT_CLOSE_DELAY_MS);
      }
    };
    const focusIn = (event: FocusEvent) => {
      const target = event.target;
      if (!(target instanceof Element)) return;
      const element = target.closest<HTMLElement>("[data-first-run-hint]");
      const kind = element === null ? null : hintKind(element);
      if (element === null || kind === null || !enabled(kind)) return;
      if (!element.matches(":focus-visible")) return;
      open(kind, element);
    };
    const focusOut = (event: FocusEvent) => {
      const target = event.target;
      if (!(target instanceof Element)) return;
      if (target.closest("[data-first-run-hint]") === null) return;
      const related = event.relatedTarget;
      if (related instanceof Node && surface.current?.contains(related)) return;
      close();
    };
    const press = (event: MouseEvent) => {
      const target = event.target;
      if (!(target instanceof Element)) return;
      const element = target.closest<HTMLElement>("[data-first-run-hint]");
      const kind = element === null ? null : hintKind(element);
      if (element === null || kind === null || !enabled(kind)) return;
      if (kind === "spaces") firstRunPreferencesStore.getState().stopSpacesPulse();
      else firstRunPreferencesStore.getState().stopFriendsPulse();
      close();
    };
    const lost = () => close();
    document.addEventListener("pointerover", pointerOver);
    document.addEventListener("pointerout", pointerOut);
    document.addEventListener("focusin", focusIn);
    document.addEventListener("focusout", focusOut);
    document.addEventListener("click", press, true);
    window.addEventListener("blur", lost);
    return () => {
      document.removeEventListener("pointerover", pointerOver);
      document.removeEventListener("pointerout", pointerOut);
      document.removeEventListener("focusin", focusIn);
      document.removeEventListener("focusout", focusOut);
      document.removeEventListener("click", press, true);
      window.removeEventListener("blur", lost);
      clearTimer();
    };
  }, [clearTimer, close, enabled, friendsPulse, open, spacesPulse]);

  const text = active?.kind === "friends" ? friendsText : spacesText;
  return (
    <>
      {floating.mounted && active !== null && (
        <FloatingPortal root={root}>
          <div {...floating.positionerProps} data-scope="hover-card" data-part="positioner">
            <section
              ref={(element) => {
                surface.current = element;
              }}
              role="dialog"
              aria-label={text.title}
              data-scope="hover-card"
              data-part="content"
              data-size="sm"
              data-status={floating.status}
              data-side={floating.side}
              className="hub-has-scope hub-scope-hover-card hub-has-part hub-part-content"
              onPointerEnter={clearTimer}
            >
              <div id={hintId} data-scope="first-run-hint" data-part="content"
                className="hub-has-scope hub-scope-first-run-hint hub-has-part hub-part-content"
              >
                <p data-scope="first-run-hint" data-part="title" data-type="row-title"
                  className="hub-has-scope hub-scope-first-run-hint hub-has-part hub-part-title"
                >
                  {text.title}
                </p>
                <p data-scope="first-run-hint" data-part="line" data-type="body"
                  className="hub-has-scope hub-scope-first-run-hint hub-has-part hub-part-line"
                >
                  {text.line}
                </p>
              </div>
            </section>
          </div>
        </FloatingPortal>
      )}
    </>
  );
}
