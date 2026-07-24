import {
  cloneElement,
  useId,
  useState,
  type ReactElement,
} from "react";

export function HubTooltip({
  label,
  children,
}: {
  label: string;
  children: ReactElement<{
    "aria-describedby"?: string;
    onBlur?: () => void;
    onFocus?: () => void;
    onMouseEnter?: () => void;
    onMouseLeave?: () => void;
    onKeyDown?: (event: React.KeyboardEvent) => void;
  }>;
}) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const trigger = cloneElement(children, {
    "aria-describedby": open ? id : children.props["aria-describedby"],
    onBlur: () => {
      children.props.onBlur?.();
      setOpen(false);
    },
    onFocus: () => {
      children.props.onFocus?.();
      setOpen(true);
    },
    onMouseEnter: () => {
      children.props.onMouseEnter?.();
      setOpen(true);
    },
    onMouseLeave: () => {
      children.props.onMouseLeave?.();
      setOpen(false);
    },
    onKeyDown: (event) => {
      children.props.onKeyDown?.(event);
      if (event.key === "Escape") {
        setOpen(false);
      }
    },
  });

  return (
    <span className="hub-tooltip-anchor">
      {trigger}
      {open && (
        <span id={id} role="tooltip" className="hub-tooltip">
          {label}
        </span>
      )}
    </span>
  );
}
