import type { HTMLAttributes, ReactNode } from "react";

export function HubStatus({
  variant,
  icon,
  children,
  className,
  ...props
}: HTMLAttributes<HTMLSpanElement> & {
  variant: "info" | "pending" | "success" | "warning" | "danger" | "offline";
  icon?: ReactNode;
  children: ReactNode;
}) {
  return (
    <span
      className={[
        "hub-status",
        `hub-status-${variant}`,
        className,
      ]
        .filter(Boolean)
        .join(" ")}
      {...props}
    >
      {icon}
      <span>{children}</span>
    </span>
  );
}
