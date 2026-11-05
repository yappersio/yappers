import { anatomyClass, anatomyProps } from "../anatomy";
import {
  createContext,
  forwardRef,
  useContext,
  useEffect,
  useId,
  useRef,
  type InputHTMLAttributes,
  type ReactNode,
} from "react";

import { HubSpinner } from "./HubSpinner";

export type HubCheckboxChecked = boolean | "indeterminate";

export interface HubCheckboxProps
  extends Omit<InputHTMLAttributes<HTMLInputElement>, "size" | "type" | "checked" | "onChange"> {
  checked: HubCheckboxChecked;
  onCheckedChange(checked: boolean): void;
  label: ReactNode;
  description?: ReactNode;
  size?: 16 | 20;
  /**
   * A persisted toggle still round-tripping: shows a spinner in place of the
   * indicator (design-system 6.18). The input stays enabled and focused
   * (`aria-busy` and `aria-disabled`), and changes are ignored until the
   * store settles the value.
   */
  busy?: boolean;
}

/** What a `HubCheckboxGroup` tells its checkboxes: its message id and whether it is invalid. */
interface CheckboxGroupContextValue {
  readonly messageId: string | undefined;
  readonly invalid: boolean;
}

const CheckboxGroupContext = createContext<CheckboxGroupContextValue | null>(null);

/**
 * design-system 6.18: the native checkbox stays the accessibility substrate
 * (focusable, laid over `control`, never `display: none`) while `control`
 * paints the box and `indicator` draws the check or dash inline, so the
 * check's `stroke-dashoffset` draw-on animates in CSS alone. The name comes
 * from the label part alone and the description is the accessible
 * description, never folded into the name.
 */
export const HubCheckbox = forwardRef<HTMLInputElement, HubCheckboxProps>(function HubCheckbox(
  {
    checked,
    onCheckedChange,
    label,
    description,
    size = 16,
    busy = false,
    className,
    disabled,
    id: idProp,
    "aria-describedby": describedByProp,
    ...props
  },
  ref,
) {
  const generatedId = useId();
  const labelId = useId();
  const descriptionId = useId();
  const group = useContext(CheckboxGroupContext);
  const id = idProp ?? generatedId;
  const indeterminate = checked === "indeterminate";
  const state = indeterminate ? "indeterminate" : checked ? "checked" : "unchecked";
  const inputRef = useRef<HTMLInputElement | null>(null);
  const describedBy = [
    description !== undefined ? descriptionId : undefined,
    group?.messageId,
    describedByProp,
  ].filter((value): value is string => value !== undefined);

  useEffect(() => {
    if (inputRef.current !== null) inputRef.current.indeterminate = indeterminate;
  }, [indeterminate]);

  return (
    <label
      htmlFor={id}
      className={anatomyClass("checkbox", "root", ["hub-checkbox", className].filter(Boolean).join(" "))}
      data-scope="checkbox"
      data-part="root"
      data-state={state}
      data-disabled={disabled === true ? "" : undefined}
      data-busy={busy ? "" : undefined}
      data-invalid={group?.invalid === true ? "" : undefined}
      data-size={size}
    >
      <input
        ref={(node) => {
          inputRef.current = node;
          if (typeof ref === "function") ref(node);
          else if (ref !== null) ref.current = node;
        }}
        id={id}
        type="checkbox"
        {...anatomyProps("input", {
"data-scope": "checkbox",
"data-part": "input",
"aria-labelledby": labelId,
"aria-describedby": describedBy.length > 0 ? describedBy.join(" ") : undefined,
"aria-invalid": group?.invalid === true ? true : undefined,
"aria-busy": busy ? true : undefined,
"aria-disabled": busy ? true : undefined,
"checked": checked === true,
"disabled": disabled,
"onChange": (event) => {
          // Busy: the value is controlled, so ignoring the change lets React
          // restore it; the input keeps focus (native disabled would drop it).
          if (!busy) onCheckedChange(event.target.checked);
        },
...(props)
})}
      />
      <span data-scope="checkbox" data-part="control" aria-hidden="true" className="hub-has-scope hub-scope-checkbox hub-has-part hub-part-control">
        {busy ? <HubSpinner size={12} /> : <CheckboxGlyph state={state} />}
      </span>
      <span id={labelId} data-scope="checkbox" data-part="label" data-type="body" className="hub-has-scope hub-scope-checkbox hub-has-part hub-part-label">
        {label}
      </span>
      {description !== undefined && (
        <span id={descriptionId} data-scope="checkbox" data-part="description" data-type="caption" className="hub-has-scope hub-scope-checkbox hub-has-part hub-part-description">
          {description}
        </span>
      )}
    </label>
  );
});

function CheckboxGlyph({ state }: { state: "checked" | "unchecked" | "indeterminate" }) {
  if (state === "unchecked") return null;
  return (
    <svg viewBox="0 0 16 16" width="12" height="12" fill="none" aria-hidden="true" data-scope="checkbox" data-part="indicator" className="hub-has-scope hub-scope-checkbox hub-has-part hub-part-indicator">
      {state === "indeterminate" ? (
        <path d="M3.5 8h9" stroke="currentColor" strokeWidth="2" strokeLinecap="round" />
      ) : (
        <path d="M3 8.5l3 3 7-7" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
      )}
    </svg>
  );
}

export interface HubCheckboxGroupProps {
  legend: string;
  message?: ReactNode;
  invalid?: boolean;
  children: ReactNode;
  className?: string;
}

/**
 * `checkbox-group` (design-system 6.18): a `<fieldset>` whose message (the
 * failure explanation of a persisted toggle, for example) is every item's
 * accessible description, and whose `invalid` marks every item invalid.
 */
export function HubCheckboxGroup({ legend, message, invalid, children, className }: HubCheckboxGroupProps) {
  const messageId = useId();
  const hasMessage = message !== undefined;
  return (
    <fieldset
      className={anatomyClass("checkbox-group", "root", ["hub-checkbox-group", className].filter(Boolean).join(" "))}
      data-scope="checkbox-group"
      data-part="root"
      data-invalid={invalid === true ? "" : undefined}
    >
      <legend data-scope="checkbox-group" data-part="legend" data-type="row-title" className="hub-has-scope hub-scope-checkbox-group hub-has-part hub-part-legend">
        {legend}
      </legend>
      <CheckboxGroupContext value={{ messageId: hasMessage ? messageId : undefined, invalid: invalid === true }}>
        <div data-scope="checkbox-group" data-part="items" className="hub-has-scope hub-scope-checkbox-group hub-has-part hub-part-items">
          {children}
        </div>
      </CheckboxGroupContext>
      {hasMessage && (
        <div id={messageId} data-scope="checkbox-group" data-part="message" data-type="caption" className="hub-has-scope hub-scope-checkbox-group hub-has-part hub-part-message">
          {message}
        </div>
      )}
    </fieldset>
  );
}
