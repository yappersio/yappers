import { anatomyClass } from "../anatomy";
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
 * Onboarding progress (design-system 6.44). Skins draw the marker style
 * (Sky dots on a flight line, Night stations, Aperture f-stop ticks, Horizon
 * beacons, Pixel segments, Relay "01 // 04"); `label` is visually hidden by
 * the skin where markers carry the meaning alone, never removed from the DOM.
 */
export function HubStepper({ steps, className }: HubStepperProps) {
  return (
    <ol className={anatomyClass("stepper", "root", ["hub-stepper", className].filter(Boolean).join(" "))} role="list" data-scope="stepper" data-part="root">
      {steps.map((step) => (
        <li
          key={step.id}
          aria-current={step.status === "current" ? "step" : undefined}
          data-scope="stepper"
          data-part="step"
          data-state={step.status} className="hub-has-scope hub-scope-stepper hub-has-part hub-part-step"
        >
          <span data-scope="stepper" data-part="marker" aria-hidden="true" className="hub-has-scope hub-scope-stepper hub-has-part hub-part-marker" />
          <span data-scope="stepper" data-part="label" data-type="caption" className="hub-has-scope hub-scope-stepper hub-has-part hub-part-label">
            {step.label}
          </span>
        </li>
      ))}
    </ol>
  );
}
