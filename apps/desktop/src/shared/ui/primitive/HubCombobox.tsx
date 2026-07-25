import { Check, ChevronDown } from "lucide-react";
import {
  forwardRef,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type InputHTMLAttributes,
} from "react";

type HubComboboxProps = Omit<
  InputHTMLAttributes<HTMLInputElement>,
  "list"
> & {
  options: readonly string[];
  triggerLabel: string;
  onValueChange?(value: string): void;
};

export const HubCombobox = forwardRef<HTMLInputElement, HubComboboxProps>(
  function HubCombobox(
    {
      options,
      className,
      id,
      value,
      defaultValue,
      triggerLabel,
      disabled,
      onChange,
      onValueChange,
      onFocus,
      onKeyDown,
      ...props
    },
    forwardedRef,
  ) {
    const generatedId = useId();
    const inputId = id ?? `${generatedId}-input`;
    const listId = `${generatedId}-listbox`;
    const rootRef = useRef<HTMLDivElement>(null);
    const inputRef = useRef<HTMLInputElement>(null);
    const [open, setOpen] = useState(false);
    const [uncontrolledValue, setUncontrolledValue] = useState(
      String(defaultValue ?? ""),
    );
    const [activeIndex, setActiveIndex] = useState(0);
    const currentValue =
      value === undefined ? uncontrolledValue : String(value ?? "");
    const normalizedQuery = currentValue.trim().toLocaleLowerCase();
    const filteredOptions = useMemo(() => {
      const matches =
        normalizedQuery.length === 0
          ? [...options]
          : options.filter((option) =>
              option.toLocaleLowerCase().includes(normalizedQuery),
            );
      const custom = currentValue.trim();
      return custom.length > 0 &&
        !options.some(
          (option) =>
            option.toLocaleLowerCase() === custom.toLocaleLowerCase(),
        )
        ? [custom, ...matches]
        : matches;
    }, [currentValue, normalizedQuery, options]);

    useEffect(() => {
      if (!open) return;
      const closeOutside = (event: PointerEvent) => {
        if (
          event.target instanceof Node &&
          !rootRef.current?.contains(event.target)
        ) {
          setOpen(false);
        }
      };
      document.addEventListener("pointerdown", closeOutside);
      return () => document.removeEventListener("pointerdown", closeOutside);
    }, [open]);

    useEffect(() => {
      setActiveIndex((index) =>
        Math.min(index, Math.max(filteredOptions.length - 1, 0)),
      );
    }, [filteredOptions.length]);

    function select(option: string) {
      if (value === undefined) setUncontrolledValue(option);
      onValueChange?.(option);
      setOpen(false);
      inputRef.current?.focus({ preventScroll: true });
    }

    return (
      <div
        ref={rootRef}
        className={["hub-combobox-root", className]
          .filter(Boolean)
          .join(" ")}
      >
        <input
          {...props}
          ref={(element) => {
            inputRef.current = element;
            if (typeof forwardedRef === "function") {
              forwardedRef(element);
            } else if (forwardedRef !== null) {
              forwardedRef.current = element;
            }
          }}
          id={inputId}
          value={currentValue}
          disabled={disabled}
          role="combobox"
          aria-autocomplete="list"
          aria-expanded={open}
          aria-controls={listId}
          aria-activedescendant={
            open && filteredOptions.length > 0
              ? `${listId}-option-${activeIndex}`
              : undefined
          }
          className="hub-combobox"
          onChange={(event) => {
            if (value === undefined) setUncontrolledValue(event.target.value);
            onChange?.(event);
            setOpen(true);
            setActiveIndex(0);
          }}
          onFocus={(event) => {
            setOpen(true);
            onFocus?.(event);
          }}
          onKeyDown={(event) => {
            if (event.key === "ArrowDown") {
              event.preventDefault();
              setOpen(true);
              setActiveIndex((index) =>
                Math.min(index + 1, filteredOptions.length - 1),
              );
            } else if (event.key === "ArrowUp") {
              event.preventDefault();
              setOpen(true);
              setActiveIndex((index) => Math.max(index - 1, 0));
            } else if (
              event.key === "Enter" &&
              open &&
              filteredOptions[activeIndex] !== undefined
            ) {
              event.preventDefault();
              select(filteredOptions[activeIndex]);
            } else if (event.key === "Escape") {
              setOpen(false);
            }
            onKeyDown?.(event);
          }}
        />
        <button
          className="hub-combobox-trigger"
          type="button"
          tabIndex={-1}
          aria-label={triggerLabel}
          aria-expanded={open}
          aria-controls={listId}
          disabled={disabled}
          onClick={() => {
            setOpen((current) => !current);
            inputRef.current?.focus({ preventScroll: true });
          }}
        >
          <ChevronDown aria-hidden="true" size={16} />
        </button>
        {open && filteredOptions.length > 0 && (
          <div className="hub-combobox-popup" id={listId} role="listbox">
            {filteredOptions.map((option, index) => (
              <button
                id={`${listId}-option-${index}`}
                key={`${option}:${index}`}
                className="hub-combobox-option"
                type="button"
                role="option"
                aria-selected={
                  option.toLocaleLowerCase() ===
                  currentValue.trim().toLocaleLowerCase()
                }
                data-active={activeIndex === index || undefined}
                onPointerMove={() => setActiveIndex(index)}
                onPointerDown={(event) => event.preventDefault()}
                onClick={() => select(option)}
              >
                <span>{option}</span>
                <Check aria-hidden="true" size={15} />
              </button>
            ))}
          </div>
        )}
      </div>
    );
  },
);
