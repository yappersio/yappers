import { anatomyClass } from "../anatomy";
import { useId, type ReactNode } from "react";
import { mobileHaptic } from "../../../mobile/mobileHaptic";

import { HubSpinner } from "./HubSpinner";

export interface HubSwitchProps {
  checked: boolean;
  onCheckedChange(checked: boolean): void;
  /**
   * A side effect (registering a global shortcut) still round-tripping:
   * thumb spinner, `aria-busy` and `aria-disabled`, snaps back on failure
   * (design-system 6.20). The input stays enabled, so focus stays on it.
   */
  busy?: boolean;
  label: ReactNode;
  description?: ReactNode;
  size?: "sm" | "md";
  disabled?: boolean;
  className?: string;
}

/**
 * design-system 6.20: the label is constant regardless of state (Space and
 * Enter toggle through the native `role="switch"` checkbox). The off track
 * and off thumb draw `--hub-switch-edge`; the on state relies on
 * `--hub-switch-track-on` / `-thumb-on` reaching 3:1 on their own. The name
 * comes from the label part and the description is the accessible
 * description.
 */
export function HubSwitch({
  checked,
  onCheckedChange,
  busy = false,
  label,
  description,
  size = "md",
  disabled = false,
  className,
}: HubSwitchProps) {
  const id = useId();
  const labelId = useId();
  const descriptionId = useId();
  const state = checked ? "checked" : "unchecked";
  return (
    <label
      htmlFor={id}
      className={anatomyClass("switch", "root", ["hub-switch", className].filter(Boolean).join(" "))}
      data-scope="switch"
      data-part="root"
      data-size={size}
      data-state={state}
      data-busy={busy ? "" : undefined}
      data-disabled={disabled ? "" : undefined}
    >
      <input
        id={id}
        type="checkbox"
        role="switch"
        checked={checked}
        disabled={disabled}
        aria-labelledby={labelId}
        aria-describedby={description !== undefined ? descriptionId : undefined}
        aria-busy={busy ? true : undefined}
        aria-disabled={busy ? true : undefined}
        data-scope="switch"
        data-part="input"
        onChange={(event) => {
          // Busy: the value is controlled, so ignoring the change lets React
          // restore it; the input keeps focus (native disabled would drop it).
          if (!busy) { mobileHaptic("toggle"); onCheckedChange(event.target.checked); }
        }} className="hub-has-scope hub-scope-switch hub-has-part hub-part-input"
      />
      <span data-scope="switch" data-part="track" data-state={state} aria-hidden="true" className="hub-has-scope hub-scope-switch hub-has-part hub-part-track">
        <span data-scope="switch" data-part="thumb" data-state={state} className="hub-has-scope hub-scope-switch hub-has-part hub-part-thumb">
          <span data-scope="switch" data-part="thumb-icon" className="hub-has-scope hub-scope-switch hub-has-part hub-part-thumb-icon" />
          {busy && (
            <span data-scope="switch" data-part="busy-indicator" className="hub-has-scope hub-scope-switch hub-has-part hub-part-busy-indicator">
              <HubSpinner size={12} />
            </span>
          )}
        </span>
      </span>
      <span id={labelId} data-scope="switch" data-part="label" data-type="row-title" className="hub-has-scope hub-scope-switch hub-has-part hub-part-label">
        {label}
      </span>
      {description !== undefined && (
        <span id={descriptionId} data-scope="switch" data-part="description" data-type="caption" className="hub-has-scope hub-scope-switch hub-has-part hub-part-description">
          {description}
        </span>
      )}
    </label>
  );
}
