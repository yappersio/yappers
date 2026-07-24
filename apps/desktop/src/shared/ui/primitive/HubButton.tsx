import {
  forwardRef,
  type ButtonHTMLAttributes,
  type ReactNode,
} from "react";

interface HubButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: "primary" | "secondary" | "quiet" | "danger";
  size?: "compact" | "default" | "large";
  busy?: boolean;
  children: ReactNode;
}

export const HubButton = forwardRef<HTMLButtonElement, HubButtonProps>(
  function HubButton(
    {
      variant = "secondary",
      size = "default",
      busy = false,
      className,
      disabled,
      children,
      ...props
    },
    ref,
  ) {
    return (
      <button
        ref={ref}
        className={joinClassNames(
          "hub-button",
          `hub-button-${variant}`,
          `hub-button-${size}`,
          className,
        )}
        disabled={disabled || busy}
        aria-busy={busy || undefined}
        {...props}
      >
        {children}
      </button>
    );
  },
);

interface HubIconButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  label: string;
  size?: "compact" | "default";
  children: ReactNode;
}

export const HubIconButton = forwardRef<HTMLButtonElement, HubIconButtonProps>(
  function HubIconButton(
    { label, size = "default", className, children, ...props },
    ref,
  ) {
    return (
      <button
        ref={ref}
        className={joinClassNames(
          "hub-icon-button",
          `hub-icon-button-${size}`,
          className,
        )}
        {...props}
        aria-label={label}
      >
        {children}
      </button>
    );
  },
);

function joinClassNames(...values: (string | undefined)[]) {
  return values.filter(Boolean).join(" ");
}
