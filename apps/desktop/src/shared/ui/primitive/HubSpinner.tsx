import { anatomyClass } from "../anatomy";
import { HubVisuallyHidden } from "./HubVisuallyHidden";

export type HubSpinnerSize = 12 | 16 | 20 | 24 | 32;

export interface HubSpinnerProps {
  size?: HubSpinnerSize;
  /**
   * The accessible label. Given: the spinner is `role="status"` and owns its
   * own announcement. Omitted: it sits `aria-hidden` next to text that
   * already says "loading" (design-system 6.33).
   */
  label?: string;
  className?: string;
}

/**
 * A rotating arc (design-system 6.33). The three `dot` parts are always in
 * the DOM and shown only under reduced motion, where they replace the arc as
 * stepped dots (no rotation); Pixel City's skin quantizes the rotation to 8
 * steps. Both are CSS only (`data-hub-motion`, the experience skin).
 */
export function HubSpinner({ size = 20, label, className }: HubSpinnerProps) {
  const hidden = label === undefined;
  return (
    <span
      className={anatomyClass("spinner", "root", ["hub-spinner", className].filter(Boolean).join(" "))}
      role={hidden ? undefined : "status"}
      aria-hidden={hidden ? "true" : undefined}
      data-scope="spinner"
      data-part="root"
      data-size={size}
    >
      <span data-scope="spinner" data-part="track" aria-hidden="true" className="hub-has-scope hub-scope-spinner hub-has-part hub-part-track" />
      <span data-scope="spinner" data-part="arc" aria-hidden="true" className="hub-has-scope hub-scope-spinner hub-has-part hub-part-arc" />
      <span data-scope="spinner" data-part="dots" aria-hidden="true" className="hub-has-scope hub-scope-spinner hub-has-part hub-part-dots">
        <span data-scope="spinner" data-part="dot" className="hub-has-scope hub-scope-spinner hub-has-part hub-part-dot" />
        <span data-scope="spinner" data-part="dot" className="hub-has-scope hub-scope-spinner hub-has-part hub-part-dot" />
        <span data-scope="spinner" data-part="dot" className="hub-has-scope hub-scope-spinner hub-has-part hub-part-dot" />
      </span>
      {!hidden && <HubVisuallyHidden>{label}</HubVisuallyHidden>}
    </span>
  );
}
