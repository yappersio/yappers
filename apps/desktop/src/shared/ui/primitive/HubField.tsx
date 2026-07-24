import {
  cloneElement,
  useId,
  type ReactElement,
  type ReactNode,
} from "react";

export function HubField({
  label,
  hint,
  error,
  children,
  className,
}: {
  label: string;
  hint?: string;
  error?: string | null;
  children: ReactElement<{
    id?: string;
    "aria-describedby"?: string;
    "aria-invalid"?: boolean;
  }>;
  className?: string;
}) {
  const controlId = useId();
  const detailId = useId();
  const control = cloneElement(children, {
    id: children.props.id ?? controlId,
    "aria-describedby": hint !== undefined || error
      ? detailId
      : children.props["aria-describedby"],
    "aria-invalid": error ? true : undefined,
  });

  return (
    <label className={["hub-field", className].filter(Boolean).join(" ")}>
      <span className="hub-field-label">{label}</span>
      {control}
      {(hint !== undefined || error) && (
        <span
          id={detailId}
          className={error ? "hub-field-detail hub-field-error" : "hub-field-detail"}
        >
          {error ?? hint}
        </span>
      )}
    </label>
  );
}

export function HubFieldGroup({
  children,
}: {
  children: ReactNode;
}) {
  return <div className="hub-field-group">{children}</div>;
}
