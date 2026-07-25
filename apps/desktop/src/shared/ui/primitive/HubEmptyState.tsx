import type { HTMLAttributes, ReactNode } from "react";

export function HubEmptyState({
  icon,
  title,
  description,
  children,
  className,
  ...props
}: HTMLAttributes<HTMLDivElement> & {
  icon?: ReactNode;
  title?: string;
  description: string;
  children?: ReactNode;
}) {
  return (
    <div
      className={["hub-empty-state", className].filter(Boolean).join(" ")}
      {...props}
    >
      {icon !== undefined && <span className="hub-empty-icon">{icon}</span>}
      {title !== undefined && <strong>{title}</strong>}
      <p>{description}</p>
      {children}
    </div>
  );
}
