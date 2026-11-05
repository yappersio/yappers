import { anatomyClass } from "../anatomy";
import {
  cloneElement,
  useEffect,
  useId,
  useRef,
  useState,
  type CSSProperties,
  type ReactElement,
  type ReactNode,
} from "react";

import { HubTooltip } from "./HubTooltip";

export interface HubFieldControlProps {
  id?: string;
  "aria-describedby"?: string;
  "aria-invalid"?: boolean;
  "aria-required"?: boolean;
  /** The field's label text; names a control that is not labelable (a radiogroup, a spinbutton wrapper) too. */
  "aria-labelledby"?: string;
  /** A control that names itself keeps that name; HubField then adds no `aria-labelledby`. */
  "aria-label"?: string;
}

export interface HubFieldProps {
  label: string;
  /** Keep the accessible name without repeating a self-explanatory dialog title. */
  labelHidden?: boolean;
  /** The field's helper text (design-system 6.10); the canonical name. */
  description?: string;
  /** Legacy name for `description`, kept for existing callers. */
  hint?: string;
  error?: string | null;
  required?: boolean;
  /** An "Optional" tag shown instead of a required marker; ignored when `required` is true. */
  optionalLabel?: string;
  /** A character or selection counter, shown beside the message. */
  counter?: ReactNode;
  /**
   * The reserved message height, in lines. Defaults to the description's
   * own measured line count, at least one line (design-system 6.10),
   * re-measured by a `ResizeObserver` when the field's width or the text
   * changes.
   */
  messageLines?: number;
  /**
   * `"row"`: a settings row (F02): the label, then the description or error and the counter, left
   * of the control, wherever a settings card has the room (features/settings.css; on a phone only
   * for a control that opens a sheet). By default the label sits above the control.
   */
  layout?: "row";
  children: ReactElement<HubFieldControlProps>;
  className?: string;
}

/**
 * Every field reserves at least this many message lines, so an error never inserts one (8.1).
 * Dialogs reserve no more: a second empty line left a tall band under every dialog field; a
 * longer error is clamped with its truncation tooltip.
 */
const MIN_MESSAGE_LINES = 1;

/**
 * The wrapper for every input (design-system 6.10): a reserved message area
 * that never changes height (so a validation error never shifts the layout,
 * design-system 8.1), holding the description or the error; an error longer
 * than the reserved lines is clamped with an ellipsis and a truncation
 * tooltip. The clone-child API is unchanged from before the rebuild:
 * `children` is the one control element, wired with `id`,
 * `aria-labelledby`, `aria-describedby`, `aria-invalid` and `aria-required`.
 * A raw `input`, `textarea` or `select` child still gets the field look (a
 * compatibility rule in primitives.css, registered in guards/deprecations.ts).
 */
export function HubField({
  label,
  labelHidden = false,
  description,
  hint,
  error,
  required,
  optionalLabel,
  counter,
  messageLines,
  layout,
  children,
  className,
}: HubFieldProps) {
  const controlId = useId();
  const labelId = useId();
  const messageId = useId();
  const counterId = useId();
  const resolvedDescription = description ?? hint;
  const invalid = typeof error === "string" && error.length > 0;
  const messageText = invalid ? error : resolvedDescription;
  const [rootRef, measureRef, measuredLines] = useMeasuredLines(
    messageLines === undefined ? resolvedDescription : undefined,
  );
  const reservedLines = messageLines ?? Math.max(MIN_MESSAGE_LINES, measuredLines);

  const ownProps = children.props;
  const describedByIds = [
    messageText !== undefined ? messageId : null,
    counter !== undefined ? counterId : null,
    ownProps["aria-describedby"] ?? null,
  ].filter((id): id is string => id !== null);
  const namesItself = labelHidden || ownProps["aria-label"] !== undefined || ownProps["aria-labelledby"] !== undefined;

  const control = cloneElement(children, {
    id: ownProps.id ?? controlId,
    "aria-label": ownProps["aria-label"] ?? (labelHidden ? label : undefined),
    "aria-labelledby": namesItself ? ownProps["aria-labelledby"] : labelId,
    "aria-describedby": describedByIds.length > 0 ? describedByIds.join(" ") : undefined,
    "aria-invalid": invalid ? true : ownProps["aria-invalid"],
    "aria-required": required === true ? true : ownProps["aria-required"],
  });

  return (
    <div
      ref={rootRef}
      className={anatomyClass("field", "root", ["hub-field", className].filter(Boolean).join(" "))}
      data-scope="field"
      data-part="root"
      data-layout={layout}
      data-invalid={invalid ? "" : undefined}
      data-required={required === true ? "" : undefined}
    >
      {!labelHidden && <label className="hub-field-label hub-has-scope hub-scope-field hub-has-part hub-part-label" data-scope="field" data-part="label" htmlFor={control.props.id}>
        <span id={labelId} data-type="row-title">
          {label}
        </span>
        {required === true ? (
          <span data-scope="field" data-part="required" aria-hidden="true" className="hub-has-scope hub-scope-field hub-has-part hub-part-required">
            *
          </span>
        ) : (
          optionalLabel !== undefined && (
            <span data-scope="field" data-part="required" data-type="caption" className="hub-has-scope hub-scope-field hub-has-part hub-part-required">
              {optionalLabel}
            </span>
          )
        )}
      </label>}
      <div data-scope="field" data-part="control" className="hub-has-scope hub-scope-field hub-has-part hub-part-control">
        {control}
      </div>
      {resolvedDescription !== undefined && messageLines === undefined && (
        // A hidden mirror at the message's own width and type role, used
        // only to measure the description's natural line count; never
        // shown, never announced.
        <span ref={measureRef} aria-hidden="true" data-scope="field" data-part="measure" data-type="caption" className="hub-has-scope hub-scope-field hub-has-part hub-part-measure">
          {resolvedDescription}
        </span>
      )}
      <HubTooltip kind="truncation" content={messageText}>
        <div
          id={messageId}
          className={anatomyClass("field", "message", invalid ? "hub-field-detail hub-field-error" : "hub-field-detail")}
          data-scope="field"
          data-part="message"
          data-type="caption"
          style={{ "--lines": reservedLines } as CSSProperties}
        >
          {messageText}
        </div>
      </HubTooltip>
      {counter !== undefined && (
        <div id={counterId} data-scope="field" data-part="counter" data-type="caption" data-numeric="" className="hub-has-scope hub-scope-field hub-has-part hub-part-counter">
          {counter}
        </div>
      )}
    </div>
  );
}

export function HubFieldGroup({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <div className={anatomyClass("field-group", "root", ["hub-field-group", className].filter(Boolean).join(" "))} data-scope="field-group" data-part="root">
      {children}
    </div>
  );
}

/**
 * The description's natural line count at the field's current width,
 * re-measured by a `ResizeObserver` on the field root when its width changes
 * (never per frame, design-system 6.10) and whenever `text` changes. The
 * mirror spans the root's inline size in the message's own type role, so its
 * wrapping matches the message exactly. Returns the root ref, the mirror ref
 * and the line count (minimum 1).
 */
function useMeasuredLines(
  text: string | undefined,
): [(node: HTMLDivElement | null) => void, (node: HTMLSpanElement | null) => void, number] {
  const rootRef = useRef<HTMLDivElement | null>(null);
  const mirrorRef = useRef<HTMLSpanElement | null>(null);
  const [lines, setLines] = useState(MIN_MESSAGE_LINES);

  useEffect(() => {
    const root = rootRef.current;
    const mirror = mirrorRef.current;
    if (root === null || mirror === null || text === undefined) {
      setLines(MIN_MESSAGE_LINES);
      return;
    }
    const measure = () => {
      const lineHeight = parseFloat(getComputedStyle(mirror).lineHeight);
      const next =
        lineHeight > 0 ? Math.max(MIN_MESSAGE_LINES, Math.round(mirror.scrollHeight / lineHeight)) : MIN_MESSAGE_LINES;
      setLines((previous) => (previous === next ? previous : next));
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    let lastWidth = root.getBoundingClientRect().width;
    const observer = new ResizeObserver((entries) => {
      const width = entries[0]?.contentRect.width ?? lastWidth;
      if (width === lastWidth) return;
      lastWidth = width;
      measure();
    });
    observer.observe(root);
    return () => observer.disconnect();
  }, [text]);

  return [(node) => (rootRef.current = node), (node) => (mirrorRef.current = node), lines];
}
