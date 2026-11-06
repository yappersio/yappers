import { anatomyClass } from "../anatomy";
import { useLayoutEffect, useRef, useState } from "react";

export type HubStepperStatus = "done" | "current" | "upcoming";

export interface HubStepperStep {
  id: string;
  label: string;
  status: HubStepperStatus;
}

export interface HubStepperProps {
  steps: readonly HubStepperStep[];
  className?: string;
}

/** The steps wrapped onto a second line or overflowed their bar. */
function overflows(root: HTMLElement): boolean {
  if (root.scrollWidth > root.clientWidth + 1) return true;
  const steps = [...root.children] as HTMLElement[];
  const first = steps[0];
  if (first === undefined) return false;
  const line = first.offsetTop + first.offsetHeight / 2;
  return steps.some((step) => step.offsetTop >= line);
}

/**
 * Onboarding progress (design-system 6.44). Skins draw the marker style
 * (Sky dots on a flight line, Night stations, Aperture f-stop ticks, Horizon
 * beacons, Pixel segments, Relay "01 // 04"); `label` is visually hidden by
 * the skin where markers carry the meaning alone, never removed from the DOM.
 * The bar never wraps (test 0.0.1 #32): when the labels do not fit on one line
 * at this width, only the current step keeps its visible label; the others
 * keep theirs for assistive technology alone.
 */
export function HubStepper({ steps, className }: HubStepperProps) {
  const root = useRef<HTMLOListElement>(null);
  const [width, setWidth] = useState(0);
  const [compact, setCompact] = useState(false);
  const labels = steps.map((step) => step.label).join("\u0000");

  useLayoutEffect(() => {
    const element = root.current?.parentElement;
    if (element === null || element === undefined) return;
    const observer = new ResizeObserver(([entry]) => {
      const next = Math.round(entry?.contentRect.width ?? 0);
      setWidth((current) => (current === next ? current : next));
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  // A new width or new labels measure the full bar again first.
  useLayoutEffect(() => {
    setCompact(false);
  }, [width, labels]);
  useLayoutEffect(() => {
    const element = root.current;
    if (!compact && element !== null && overflows(element)) setCompact(true);
  }, [compact, width, labels]);

  return (
    <ol ref={root}
      className={anatomyClass("stepper", "root", ["hub-stepper", className].filter(Boolean).join(" "))}
      role="list" data-scope="stepper" data-part="root" data-fit={compact ? "current" : undefined}
      style={compact ? { flexWrap: "nowrap" } : undefined}
    >
      {steps.map((step) => (
        <li
          key={step.id}
          aria-current={step.status === "current" ? "step" : undefined}
          data-scope="stepper"
          data-part="step"
          data-state={step.status} className="hub-has-scope hub-scope-stepper hub-has-part hub-part-step"
        >
          <span data-scope="stepper" data-part="marker" aria-hidden="true" className="hub-has-scope hub-scope-stepper hub-has-part hub-part-marker" />
          {compact && step.status !== "current" ? (
            <span className="hub-visually-hidden">{step.label}</span>
          ) : (
            <span data-scope="stepper" data-part="label" data-type="caption" className="hub-has-scope hub-scope-stepper hub-has-part hub-part-label">
              {step.label}
            </span>
          )}
        </li>
      ))}
    </ol>
  );
}
