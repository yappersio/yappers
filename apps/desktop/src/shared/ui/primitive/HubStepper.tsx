import { anatomyClass } from "../anatomy";
import { useLayoutEffect, useRef, type CSSProperties } from "react";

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

/**
 * Onboarding progress (design-system 6.44; test 0.0.1 #100): one dot per step, styled per look,
 * and only the current step's label, inline after its dot; the other steps carry their label for
 * assistive technology alone. The row never wraps: it scrolls sideways inside its viewport, which
 * keeps the current step and its label in view and glides there as the steps advance.
 */
export function HubStepper({ steps, className }: HubStepperProps) {
  const viewport = useRef<HTMLDivElement>(null);
  const currentIndex = steps.findIndex((step) => step.status === "current");
  const first = useRef(true);

  useLayoutEffect(() => {
    const element = viewport.current;
    const current = element?.querySelector<HTMLElement>('[data-part="step"][data-state="current"]');
    if (element === null || element === undefined || current === null || current === undefined) return;
    const box = element.getBoundingClientRect();
    const step = current.getBoundingClientRect();
    const start = step.left - box.left + element.scrollLeft;
    const end = step.right - box.left + element.scrollLeft;
    let left = element.scrollLeft;
    if (end > left + element.clientWidth) left = end - element.clientWidth;
    if (start < left) left = start;
    const reduced = document.documentElement.dataset.hubMotion === "reduced" ||
      matchMedia("(prefers-reduced-motion: reduce)").matches;
    element.scrollTo({ left, behavior: first.current || reduced ? "auto" : "smooth" });
    first.current = false;
  }, [currentIndex, steps.length]);

  return (
    <div ref={viewport} data-scope="stepper" data-part="viewport"
      className="hub-has-scope hub-scope-stepper hub-has-part hub-part-viewport"
    >
      <ol
        className={anatomyClass("stepper", "root", ["hub-stepper", className].filter(Boolean).join(" "))}
        role="list" data-scope="stepper" data-part="root"
      >
        {steps.map((step, index) => (
          <li
            key={step.id}
            // Where the step sits along the row, -1 (first) to 1 (last): a look may bow the row
            // into an arc (Horizon's limb).
            style={{ "--hub-step-position": steps.length < 2 ? 0 : (index / (steps.length - 1)) * 2 - 1 } as CSSProperties}
            aria-current={step.status === "current" ? "step" : undefined}
            data-scope="stepper"
            data-part="step"
            data-state={step.status} className="hub-has-scope hub-scope-stepper hub-has-part hub-part-step"
          >
            <span data-scope="stepper" data-part="marker" aria-hidden="true" className="hub-has-scope hub-scope-stepper hub-has-part hub-part-marker" />
            {step.status === "current" ? (
              <span data-scope="stepper" data-part="label" data-type="caption" className="hub-has-scope hub-scope-stepper hub-has-part hub-part-label">
                {step.label}
              </span>
            ) : (
              <span className="hub-visually-hidden">{step.label}</span>
            )}
          </li>
        ))}
      </ol>
      {/* A look whose arc carries the dots puts the current name here, fixed under the arc, and
          cross-fades the names instead of moving the label with the current dot. */}
      <span data-scope="stepper" data-part="labels" aria-hidden="true"
        className="hub-has-scope hub-scope-stepper hub-has-part hub-part-labels"
      >
        {steps.map((step) => (
          <span key={step.id} data-state={step.status}
            className="hub-has-scope hub-scope-stepper hub-has-part hub-part-label-float"
          >
            {step.label}
          </span>
        ))}
      </span>
    </div>
  );
}
