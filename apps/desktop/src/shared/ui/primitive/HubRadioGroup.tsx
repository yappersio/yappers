import { anatomyClass } from "../anatomy";
import { useId, type ReactNode } from "react";

export interface HubRadioOption {
  value: string;
  label: ReactNode;
  description?: ReactNode;
  disabled?: boolean;
}

export interface HubRadioGroupProps {
  legend: string;
  options: readonly HubRadioOption[];
  value: string | null;
  onValueChange(value: string): void;
  message?: ReactNode;
  invalid?: boolean;
  disabled?: boolean;
  orientation?: "horizontal" | "vertical";
  className?: string;
}

/**
 * design-system 6.19: native radios give APG behavior for free (Tab enters
 * at the checked item, arrows move and select with wrap) -- this renders
 * real `<input type="radio">` elements, visually hidden and laid over
 * `item-control`, rather than reimplementing roving focus by hand. Each
 * radio is named by its label part alone; its description and the group
 * message are its accessible description, and an invalid group marks every
 * radio invalid.
 */
export function HubRadioGroup({
  legend,
  options,
  value,
  onValueChange,
  message,
  invalid,
  disabled = false,
  orientation = "vertical",
  className,
}: HubRadioGroupProps) {
  const name = useId();
  const messageId = useId();
  const hasMessage = message !== undefined;
  return (
    <fieldset
      className={anatomyClass("radio-group", "root", ["hub-radio-group", className].filter(Boolean).join(" "))}
      data-scope="radio-group"
      data-part="root"
      data-orientation={orientation}
      data-invalid={invalid === true ? "" : undefined}
    >
      <legend data-scope="radio-group" data-part="label" data-type="row-title" className="hub-has-scope hub-scope-radio-group hub-has-part hub-part-label">
        {legend}
      </legend>
      <div data-scope="radio-group" data-part="items" data-orientation={orientation} className="hub-has-scope hub-scope-radio-group hub-has-part hub-part-items">
        {options.map((option, index) => {
          const itemDisabled = disabled || option.disabled === true;
          const checked = value === option.value;
          const itemId = `${name}-${index}`;
          const describedBy = [
            option.description !== undefined ? `${itemId}-description` : undefined,
            hasMessage ? messageId : undefined,
          ].filter((id): id is string => id !== undefined);
          return (
            <label
              key={option.value}
              data-scope="radio-group"
              data-part="item"
              data-state={checked ? "checked" : "unchecked"}
              data-disabled={itemDisabled ? "" : undefined} className="hub-has-scope hub-scope-radio-group hub-has-part hub-part-item"
            >
              <input
                type="radio"
                name={name}
                value={option.value}
                checked={checked}
                disabled={itemDisabled}
                aria-labelledby={`${itemId}-label`}
                aria-describedby={describedBy.length > 0 ? describedBy.join(" ") : undefined}
                aria-invalid={invalid === true ? true : undefined}
                data-scope="radio-group"
                data-part="item-input"
                onChange={() => onValueChange(option.value)} className="hub-has-scope hub-scope-radio-group hub-has-part hub-part-item-input"
              />
              <span data-scope="radio-group" data-part="item-control" aria-hidden="true" className="hub-has-scope hub-scope-radio-group hub-has-part hub-part-item-control" />
              <span id={`${itemId}-label`} data-scope="radio-group" data-part="item-label" data-type="body" className="hub-has-scope hub-scope-radio-group hub-has-part hub-part-item-label">
                {option.label}
              </span>
              {option.description !== undefined && (
                <span
                  id={`${itemId}-description`}
                  data-scope="radio-group"
                  data-part="item-description"
                  data-type="caption" className="hub-has-scope hub-scope-radio-group hub-has-part hub-part-item-description"
                >
                  {option.description}
                </span>
              )}
            </label>
          );
        })}
      </div>
      {hasMessage && (
        <div id={messageId} data-scope="radio-group" data-part="message" data-type="caption" className="hub-has-scope hub-scope-radio-group hub-has-part hub-part-message">
          {message}
        </div>
      )}
    </fieldset>
  );
}
