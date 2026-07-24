export function HubSkeleton({
  shape = "line",
  width = "full",
  className,
}: {
  shape?: "line" | "avatar" | "control" | "panel";
  width?: "short" | "medium" | "long" | "full";
  className?: string;
}) {
  return (
    <span
      className={[
        "hub-skeleton",
        `hub-skeleton-${shape}`,
        `hub-skeleton-${width}`,
        className,
      ]
        .filter(Boolean)
        .join(" ")}
      aria-hidden="true"
    />
  );
}
