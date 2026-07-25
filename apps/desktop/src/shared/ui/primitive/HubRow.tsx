import type { HTMLAttributes, ReactNode } from "react";

export function HubRow({
  as: Element = "div",
  active = false,
  children,
  className,
  ...props
}: HTMLAttributes<HTMLElement> & {
  as?: "div" | "li";
  active?: boolean;
  children: ReactNode;
}) {
  return (
    <Element
      className={[
        "hub-row",
        active ? "hub-row-active" : undefined,
        className,
      ]
        .filter(Boolean)
        .join(" ")}
      {...props}
    >
      {children}
    </Element>
  );
}
