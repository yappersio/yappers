import { anatomyClass, anatomyProps } from "../anatomy";
import { forwardRef, type CSSProperties, type ReactNode, type TextareaHTMLAttributes } from "react";

export interface HubTextAreaProps extends TextareaHTMLAttributes<HTMLTextAreaElement> {
  /** `min-block-size` in rows (`--rows-min`). */
  rowsMin?: number;
  /** `max-block-size` in rows (`--rows-max`), past which the area scrolls. */
  rowsMax?: number;
  footer?: ReactNode;
  /** `plain`: no field surface or frame, for an inline editor that draws its own row band. */
  chrome?: "plain";
}

/**
 * An auto-growing multi-line field (design-system 6.13): grows instantly
 * while typing (`field-sizing: content`, with the measured-mirror fallback
 * of 5.6 where that is missing), never animated (animating growth adds
 * latency). Enter's meaning belongs to the owner (the composer); this
 * component never intercepts it.
 */
export const HubTextArea = forwardRef<HTMLTextAreaElement, HubTextAreaProps>(function HubTextArea(
  { rowsMin = 2, rowsMax = 8, footer, chrome, className, disabled, readOnly, style, ...props },
  ref,
) {
  return (
    <span
      className={anatomyClass("text-area", "control", ["hub-textarea", className].filter(Boolean).join(" "))}
      data-scope="text-area"
      data-part="control"
      data-chrome={chrome}
      data-disabled={disabled === true ? "" : undefined}
      data-readonly={readOnly === true ? "" : undefined}
      data-invalid={props["aria-invalid"] === true || props["aria-invalid"] === "true" ? "" : undefined}
    >
      <textarea
        ref={ref}
        {...anatomyProps("textarea", {
"data-scope": "text-area",
"data-part": "input",
"data-type": "body",
"autoComplete": "off",
"spellCheck": false,
"disabled": disabled,
"readOnly": readOnly,
"style": { "--rows-min": rowsMin, "--rows-max": rowsMax, ...style } as CSSProperties,
...(props)
})}
      />
      {footer !== undefined && (
        <span data-scope="text-area" data-part="footer" data-type="caption" className="hub-has-scope hub-scope-text-area hub-has-part hub-part-footer">
          {footer}
        </span>
      )}
    </span>
  );
});
