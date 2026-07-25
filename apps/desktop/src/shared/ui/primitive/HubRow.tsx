import {
  forwardRef,
  type ForwardedRef,
  type HTMLAttributes,
  type ReactNode,
} from "react";

type HubRowProps = HTMLAttributes<HTMLElement> & {
  as?: "div" | "li";
  active?: boolean;
  children: ReactNode;
};

export const HubRow = forwardRef<HTMLElement, HubRowProps>(function HubRow(
  {
    as: Element = "div",
    active = false,
    children,
    className,
    ...props
  },
  ref,
) {
  const classes = [
    "hub-row",
    active ? "hub-row-active" : undefined,
    className,
  ]
    .filter(Boolean)
    .join(" ");
  if (Element === "li") {
    return (
      <li
        ref={ref as ForwardedRef<HTMLLIElement>}
        className={classes}
        {...props}
      >
        {children}
      </li>
    );
  }
  return (
    <div
      ref={ref as ForwardedRef<HTMLDivElement>}
      className={classes}
      {...props}
    >
      {children}
    </div>
  );
});
