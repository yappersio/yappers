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
  "defaultValue" | "list" | "onChange" | "value"
> & {
  options: readonly string[];
  triggerLabel: string;
  value?: string;
  defaultValue?: string;
  suggestedLabel?: string;
  customLabel?: string;
  clearValueLabel?: string;
  useCustomLabel?(value: string): string;
  optionCountLabel?(count: number): string;
  onDraftChange?(
    value: string,
    reason: "input" | "restore" | "select",
  ): void;
  onValueChange?(value: string): void;
};

interface ComboboxOption {
  id: string;
  value: string;
  label: string;
  group: "suggested" | "custom";
}

export const HubCombobox = forwardRef<HTMLInputElement, HubComboboxProps>(
  function HubCombobox(
    {
      options,
      className,
      id,
      value,
      defaultValue,
      triggerLabel,
      suggestedLabel = "Suggested",
      customLabel = "Custom",
      clearValueLabel = "Clear status",
      useCustomLabel = (custom) => `Use "${custom}"`,
      optionCountLabel = (count) => `${count} options available`,
      disabled,
      onBlur,
      onDraftChange,
      onFocus,
      onKeyDown,
      onValueChange,
      ...props
    },
    forwardedRef,
  ) {
    const generatedId = useId();
    const inputId = id ?? `${generatedId}-input`;
    const listId = `${generatedId}-listbox`;
    const announcementId = `${generatedId}-announcement`;
    const rootRef = useRef<HTMLDivElement>(null);
    const inputRef = useRef<HTMLInputElement>(null);
    const [open, setOpen] = useState(false);
    const [uncontrolledValue, setUncontrolledValue] = useState(
      String(defaultValue ?? ""),
    );
    const committedValue =
      value === undefined ? uncontrolledValue : String(value ?? "");
    const [draftValue, setDraftValue] = useState(committedValue);
    const [activeIndex, setActiveIndex] = useState(0);
    const normalizedQuery = draftValue.trim().toLocaleLowerCase();
    const entries = useMemo<ComboboxOption[]>(() => {
      const suggestions =
        normalizedQuery.length === 0
          ? [...options]
          : options.filter((option) =>
              option.toLocaleLowerCase().includes(normalizedQuery),
            );
      const custom = draftValue.trim();
      const result: ComboboxOption[] = suggestions.map((option, index) => ({
        id: `suggested-${index}`,
        value: option,
        label: option,
        group: "suggested",
      }));
      if (
        custom.length > 0 &&
        !options.some(
          (option) =>
            option.toLocaleLowerCase() === custom.toLocaleLowerCase(),
        )
      ) {
        result.push({
          id: "custom",
          value: custom,
          label: useCustomLabel(custom),
          group: "custom",
        });
      } else if (custom.length === 0 && committedValue.trim().length > 0) {
        result.push({
          id: "clear",
          value: "",
          label: clearValueLabel,
          group: "custom",
        });
      }
      return result;
    }, [
      clearValueLabel,
      committedValue,
      draftValue,
      normalizedQuery,
      options,
      useCustomLabel,
    ]);

    useEffect(() => {
      if (!open) setDraftValue(committedValue);
    }, [committedValue, open]);

    useEffect(() => {
      if (!open) return;
      const closeOutside = (event: PointerEvent) => {
        if (
          event.target instanceof Node &&
          !rootRef.current?.contains(event.target)
        ) {
          cancelDraft();
        }
      };
      document.addEventListener("pointerdown", closeOutside);
      return () => document.removeEventListener("pointerdown", closeOutside);
    }, [committedValue, open]);

    useEffect(() => {
      setActiveIndex((index) =>
        Math.min(index, Math.max(entries.length - 1, 0)),
      );
    }, [entries.length]);

    function updateDraft(
      next: string,
      reason: "input" | "restore" | "select",
    ) {
      setDraftValue(next);
      onDraftChange?.(next, reason);
    }

    function openList() {
      if (!open) {
        setActiveIndex(0);
        setOpen(true);
      }
    }

    function cancelDraft() {
      updateDraft(committedValue, "restore");
      setOpen(false);
    }

    function select(option: ComboboxOption) {
      if (value === undefined) setUncontrolledValue(option.value);
      updateDraft(option.value, "select");
      onValueChange?.(option.value);
      setOpen(false);
      inputRef.current?.focus({ preventScroll: true });
    }

    function option(option: ComboboxOption, index: number) {
      return (
        <button
          id={`${listId}-option-${index}`}
          key={option.id}
          className="hub-combobox-option"
          type="button"
          role="option"
          aria-selected={
            option.value.toLocaleLowerCase() ===
            committedValue.trim().toLocaleLowerCase()
          }
          data-active={activeIndex === index || undefined}
          data-option-kind={option.group}
          onPointerMove={() => setActiveIndex(index)}
          onPointerDown={(event) => event.preventDefault()}
          onClick={() => select(option)}
        >
          <span>{option.label}</span>
          <Check aria-hidden="true" size={15} />
        </button>
      );
    }

    const suggested = entries.filter((entry) => entry.group === "suggested");
    const custom = entries.filter((entry) => entry.group === "custom");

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
          value={draftValue}
          disabled={disabled}
          role="combobox"
          aria-autocomplete="list"
          aria-expanded={open}
          aria-controls={listId}
          aria-activedescendant={
            open && entries.length > 0
              ? `${listId}-option-${activeIndex}`
              : undefined
          }
          className="hub-combobox"
          onBlur={(event) => {
            onBlur?.(event);
            window.requestAnimationFrame(() => {
              if (!rootRef.current?.contains(document.activeElement)) {
                cancelDraft();
              }
            });
          }}
          onChange={(event) => {
            updateDraft(event.target.value, "input");
            openList();
            setActiveIndex(0);
          }}
          onFocus={(event) => {
            openList();
            onFocus?.(event);
          }}
          onKeyDown={(event) => {
            if (event.key === "ArrowDown") {
              event.preventDefault();
              openList();
              setActiveIndex((index) =>
                Math.min(index + 1, entries.length - 1),
              );
            } else if (event.key === "ArrowUp") {
              event.preventDefault();
              openList();
              setActiveIndex((index) => Math.max(index - 1, 0));
            } else if (event.key === "Home" && open) {
              event.preventDefault();
              setActiveIndex(0);
            } else if (event.key === "End" && open) {
              event.preventDefault();
              setActiveIndex(Math.max(entries.length - 1, 0));
            } else if (
              event.key === "Enter" &&
              open &&
              entries[activeIndex] !== undefined
            ) {
              event.preventDefault();
              select(entries[activeIndex]);
            } else if (event.key === "Escape" && open) {
              event.preventDefault();
              cancelDraft();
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
          onPointerDown={(event) => event.preventDefault()}
          onClick={() => {
            if (open) {
              cancelDraft();
            } else {
              openList();
              inputRef.current?.focus({ preventScroll: true });
            }
          }}
        >
          <ChevronDown aria-hidden="true" size={16} />
        </button>
        <span
          id={announcementId}
          className="hub-visually-hidden"
          aria-live="polite"
        >
          {open ? optionCountLabel(entries.length) : ""}
        </span>
        {open && entries.length > 0 && (
          <div
            className="hub-combobox-popup"
            id={listId}
            role="listbox"
            aria-describedby={announcementId}
          >
            {suggested.length > 0 && (
              <div
                className="hub-combobox-group"
                role="group"
                aria-label={suggestedLabel}
              >
                <span className="hub-combobox-group-label" aria-hidden="true">
                  {suggestedLabel}
                </span>
                {suggested.map((entry) => option(entry, entries.indexOf(entry)))}
              </div>
            )}
            {custom.length > 0 && (
              <div
                className="hub-combobox-group"
                role="group"
                aria-label={customLabel}
              >
                <span className="hub-combobox-group-label" aria-hidden="true">
                  {customLabel}
                </span>
                {custom.map((entry) => option(entry, entries.indexOf(entry)))}
              </div>
            )}
          </div>
        )}
      </div>
    );
  },
);
