import type { HTMLAttributes, ReactNode } from "react";

export function HubAvatar({
  label,
  fallback,
  icon,
  size = "default",
  className,
  ...props
}: HTMLAttributes<HTMLSpanElement> & {
  label: string;
  fallback: string;
  icon?: ReactNode;
  size?: "compact" | "default" | "large";
}) {
  return (
    <span
      className={[
        "hub-avatar",
        `hub-avatar-${size}`,
        className,
      ]
        .filter(Boolean)
        .join(" ")}
      role="img"
      aria-label={label}
      {...props}
    >
      {icon ?? fallback.slice(0, 1).toLocaleUpperCase()}
    </span>
  );
}
