import { anatomyProps } from "../anatomy";
import {
  forwardRef,
  useEffect,
  useRef,
  useState,
  type ChangeEvent,
  type FocusEvent,
  type InputHTMLAttributes,
  type PointerEvent,
  type ReactNode,
} from "react";

export type HubFieldSize = "sm" | "md" | "lg";

/**
 * The shared chrome behind every single-line text control (design-system
 * 6.11): the frame, focus and filled tracking, leading/trailing slots and
 * the platform defaults every text field wants. `scope` is the anatomy
 * `data-scope` -- `HubTextField` uses `"text-field"`, `HubSecretField` and
 * `HubSearchField` reuse this chrome under their own scope so their parts
 * stay `leading` / `input` / `trailing` without duplicating this component.
 */
export interface HubTextFieldChromeProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "size"> {
  scope: string;
  leading?: ReactNode;
  trailing?: ReactNode;
  size?: HubFieldSize;
  busy?: boolean;
}

export const HubTextFieldChrome = forwardRef<HTMLInputElement, HubTextFieldChromeProps>(
  function HubTextFieldChrome(
    {
      scope,
      leading,
      trailing,
      size = "md",
      busy = false,
      className,
      disabled,
      readOnly,
      value,
      defaultValue,
      onFocus,
      onBlur,
      onChange,
      "aria-invalid": ariaInvalid,
      ...props
    },
    ref,
  ) {
    const inputRef = useRef<HTMLInputElement | null>(null);
    const [focused, setFocused] = useState(false);
    const [filled, setFilled] = useState(() => hasText(value ?? defaultValue));

    useEffect(() => {
      if (value !== undefined) setFilled(hasText(value));
    }, [value]);

    const handleFocus = (event: FocusEvent<HTMLInputElement>) => {
      setFocused(true);
      onFocus?.(event);
    };
    const handleBlur = (event: FocusEvent<HTMLInputElement>) => {
      setFocused(false);
      onBlur?.(event);
    };
    const handleChange = (event: ChangeEvent<HTMLInputElement>) => {
      if (value === undefined) setFilled(hasText(event.target.value));
      onChange?.(event);
    };
    // A pointer-down anywhere in the control's own padding focuses the
    // input, as a native text field's chrome would (design-system 6.11);
    // a press on a leading/trailing button keeps its own target.
    const handlePointerDown = (event: PointerEvent<HTMLSpanElement>) => {
      const target = event.target as HTMLElement;
      if (target === inputRef.current || target.closest("button, a, [role='button']") !== null) return;
      event.preventDefault();
      inputRef.current?.focus();
    };

    return (
      <span
        {...anatomyProps("span", {
"className": ["hub-text-field", className].filter(Boolean).join(" "),
"data-scope": scope,
"data-part": "control",
"data-size": size,
"data-focus": focused ? "" : undefined,
"data-filled": filled ? "" : undefined,
"data-invalid": ariaInvalid ? "" : undefined,
"data-disabled": disabled === true ? "" : undefined,
"data-readonly": readOnly === true ? "" : undefined,
"data-busy": busy ? "" : undefined,
"onPointerDown": handlePointerDown
})}
      >
        {leading !== undefined && (
          <span {...anatomyProps("span", {
"data-scope": scope,
"data-part": "leading"
})}>
            {leading}
          </span>
        )}
        <input
          ref={(node) => {
            inputRef.current = node;
            if (typeof ref === "function") ref(node);
            else if (ref !== null) ref.current = node;
          }}
          {...anatomyProps<"input", InputHTMLAttributes<HTMLInputElement> & {
            "data-scope": string; "data-part": string; "data-type": string;
          }>("input", {
"data-scope": scope,
"data-part": "input",
"data-type": "body",
"autoComplete": "off",
"autoCapitalize": "off",
"spellCheck": false,
"disabled": disabled,
"readOnly": readOnly,
"aria-invalid": ariaInvalid,
"aria-busy": busy || undefined,
"value": value,
"defaultValue": defaultValue,
"onFocus": handleFocus,
"onBlur": handleBlur,
"onChange": handleChange,
...(props)
})}
        />
        {trailing !== undefined && (
          <span {...anatomyProps("span", {
"data-scope": scope,
"data-part": "trailing"
})}>
            {trailing}
          </span>
        )}
      </span>
    );
  },
);

function hasText(value: unknown): boolean {
  return typeof value === "string" ? value.length > 0 : value !== undefined && value !== null;
}

export interface HubTextFieldProps extends Omit<HubTextFieldChromeProps, "scope" | "type"> {
  type?: "text" | "search" | "email" | "url" | "tel" | "password";
}

/** A plain single-line text field (design-system 6.11). */
export const HubTextField = forwardRef<HTMLInputElement, HubTextFieldProps>(function HubTextField(props, ref) {
  return <HubTextFieldChrome ref={ref} scope="text-field" type="text" {...props} />;
});
