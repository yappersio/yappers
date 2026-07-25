import {
  forwardRef,
  useId,
  type InputHTMLAttributes,
} from "react";

export const HubCombobox = forwardRef<
  HTMLInputElement,
  InputHTMLAttributes<HTMLInputElement> & {
    options: readonly string[];
  }
>(function HubCombobox(
  { options, className, id, list, ...props },
  ref,
) {
  const generatedId = useId();
  const listId = list ?? `${id ?? generatedId}-options`;
  return (
    <>
      <input
        ref={ref}
        id={id}
        list={listId}
        role="combobox"
        aria-autocomplete="list"
        className={["hub-combobox", className].filter(Boolean).join(" ")}
        {...props}
      />
      <datalist id={listId}>
        {options.map((option) => (
          <option key={option} value={option} />
        ))}
      </datalist>
    </>
  );
});
