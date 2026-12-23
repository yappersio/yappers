import { anatomyClass, anatomyProps } from "../anatomy";
// Combobox (design-system 6.17): an editable, filtering input with
// suggestions. The existing API is kept; its strings are props only (no
// built-in English): without `useCustomLabel` the custom row shows the typed
// text, without `clearValueLabel` no clear row is offered, and without
// `optionCountLabel` nothing is announced. DOM focus stays in the input; the
// list portals into the floating layer and is registered with the layer
// stack (Escape and outside presses close it and restore the draft).
// Filtering is locale-aware and diacritic-insensitive, and the matched run is
// marked (`item-match`).

import { FloatingPortal } from "@floating-ui/react";
import { Check, ChevronDown } from "lucide-react";
import {
  forwardRef,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type InputHTMLAttributes,
  type ReactNode,
} from "react";

import { isImeKey } from "../composite/sendMorphModel";
import { useLayer } from "../overlay/layerStack";
import { useHubFloating } from "../overlay/useHubFloating";
import { useLayerRoot } from "../overlay/useLayerRoot";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import { MobileCombobox } from "../../../mobile/MobileCombobox";

export type HubComboboxProps = Omit<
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
  onDraftChange?(value: string, reason: "input" | "restore" | "select"): void;
  onValueChange?(value: string): void;
  /** `false`: a static specimen (galleries, markup tests): the list renders in place; with `defaultOpen`, open. */
  portal?: boolean;
  defaultOpen?: boolean;
};

interface ComboboxOption {
  id: string;
  value: string;
  label: string;
  group: "suggested" | "custom";
  /** The matched run in `label`, as [start, end). */
  match: readonly [number, number] | null;
}

/**
 * Folds text for matching: decomposed, marks stripped, lower-cased, dotless
 * i as i, so "\u0130stanbul" matches "istanbul". Returns the folded text and, per
 * folded character, the index of the original character it came from.
 */
export function foldForMatch(text: string): { folded: string; source: number[] } {
  let folded = "";
  const source: number[] = [];
  [...text].forEach((character, index) => {
    const base = character
      .normalize("NFD")
      .replace(/\p{M}/gu, "")
      .toLowerCase()
      .replace(/\u0131/g, "i");
    for (const part of base) {
      folded += part;
      source.push(index);
    }
  });
  return { folded, source };
}

/** The [start, end) run of `label` that `query` matches, in original characters; null when none. */
export function matchRange(label: string, query: string): readonly [number, number] | null {
  const needle = foldForMatch(query.trim()).folded;
  if (needle === "") return null;
  const { folded, source } = foldForMatch(label);
  const at = folded.indexOf(needle);
  if (at === -1) return null;
  const start = source[at] ?? 0;
  const end = (source[at + needle.length - 1] ?? start) + 1;
  return [start, end];
}

function MatchedText({ label, match }: { label: string; match: readonly [number, number] | null }) {
  if (match === null) return <>{label}</>;
  const characters = [...label];
  return (
    <>
      {characters.slice(0, match[0]).join("")}
      <mark data-scope="combobox" data-part="item-match" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-item-match">
        {characters.slice(match[0], match[1]).join("")}
      </mark>
      {characters.slice(match[1]).join("")}
    </>
  );
}

export const HubCombobox = forwardRef<HTMLInputElement, HubComboboxProps>(function HubCombobox(props, ref) {
  return isMobileRuntime() && props.portal !== false ? <MobileCombobox {...props} ref={ref} /> : <DesktopHubCombobox {...props} ref={ref} />;
});

const DesktopHubCombobox = forwardRef<HTMLInputElement, HubComboboxProps>(function DesktopHubCombobox(
  {
    options,
    className,
    id,
    value,
    defaultValue,
    triggerLabel,
    suggestedLabel,
    customLabel,
    clearValueLabel,
    useCustomLabel,
    optionCountLabel,
    disabled,
    onBlur,
    onDraftChange,
    onFocus,
    onKeyDown,
    onValueChange,
    portal = true,
    defaultOpen = false,
    ...props
  },
  forwardedRef,
) {
  const staticSpecimen = !portal;
  const generatedId = useId();
  const inputId = id ?? `${generatedId}-input`;
  const listId = `${generatedId}-listbox`;
  const announcementId = `${generatedId}-announcement`;
  const rootRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const root = useLayerRoot("floating");
  const [open, setOpen] = useState(staticSpecimen && defaultOpen);
  const [uncontrolledValue, setUncontrolledValue] = useState(String(defaultValue ?? ""));
  const committedValue = value === undefined ? uncontrolledValue : String(value ?? "");
  const [draftValue, setDraftValue] = useState(committedValue);
  const [activeIndex, setActiveIndex] = useState(0);
  const draftRef = useRef(draftValue);
  const committedRef = useRef(committedValue);
  draftRef.current = draftValue;
  committedRef.current = committedValue;
  const entries = useMemo<ComboboxOption[]>(() => {
    const query = draftValue.trim();
    const suggestions = options
      .map((option) => ({ option, match: matchRange(option, query) }))
      .filter(({ match }) => query === "" || match !== null);
    const result: ComboboxOption[] = suggestions.map(({ option, match }, index) => ({
      id: `suggested-${index}`,
      value: option,
      label: option,
      group: "suggested",
      match,
    }));
    const foldedQuery = foldForMatch(query).folded;
    if (query.length > 0 && !options.some((option) => foldForMatch(option).folded === foldedQuery)) {
      result.push({
        id: "custom",
        value: query,
        label: useCustomLabel === undefined ? query : useCustomLabel(query),
        group: "custom",
        match: null,
      });
    } else if (query.length === 0 && committedValue.trim().length > 0 && clearValueLabel !== undefined) {
      result.push({ id: "clear", value: "", label: clearValueLabel, group: "custom", match: null });
    }
    return result;
  }, [clearValueLabel, committedValue, draftValue, options, useCustomLabel]);
  const listShown = open && entries.length > 0;

  const floating = useHubFloating("combobox", {
    open: listShown && !staticSpecimen,
    onOpenChange: (next, _event, reason) => {
      if (next) return;
      if (reason === "escape-key") cancelDraft();
      else leave();
    },
  });

  useLayer(listShown && !staticSpecimen, {
    kind: "combobox",
    element: () => floating.refs.floating.current,
    inside: (target) => rootRef.current?.contains(target) ?? false,
    onDismiss: (reason) => (reason === "escape" ? cancelDraft() : leave()),
    opener: inputRef.current,
  });

  useEffect(() => {
    if (!open) setDraftValue(committedValue);
  }, [committedValue, open]);

  useEffect(() => {
    setActiveIndex((index) => Math.min(index, Math.max(entries.length - 1, 0)));
  }, [entries.length]);

  function updateDraft(next: string, reason: "input" | "restore" | "select") {
    setDraftValue(next);
    onDraftChange?.(next, reason);
  }

  function openList(highlight = true) {
    if (!open) {
      setActiveIndex(highlight ? 0 : -1);
      setOpen(true);
    }
  }

  function cancelDraft() {
    updateDraft(committedValue, "restore");
    setOpen(false);
  }

  /** Leaves the field: where a value of one's own is welcome, what was typed stays. */
  function leave() {
    const typed = draftRef.current.trim();
    if (useCustomLabel !== undefined && typed !== "" && typed !== committedRef.current.trim()) commit(typed);
    else cancelDraft();
  }

  function commit(next: string) {
    draftRef.current = next;
    committedRef.current = next;
    if (value === undefined) setUncontrolledValue(next);
    updateDraft(next, "select");
    onValueChange?.(next);
    setOpen(false);
  }

  function select(option: ComboboxOption) {
    commit(option.value);
    inputRef.current?.focus({ preventScroll: true });
  }

  function optionRow(option: ComboboxOption, index: number): ReactNode {
    const selected = foldForMatch(option.value).folded === foldForMatch(committedValue.trim()).folded;
    return (
      <div
        id={`${listId}-option-${index}`}
        key={option.id}
        role="option"
        aria-selected={selected}
        {...anatomyProps("div", {
"data-scope": "combobox",
"data-part": option.group === "custom" ? "create-item" : "item",
"data-value": option.value,
"data-highlighted": activeIndex === index ? "" : undefined,
"data-selected": selected ? "" : undefined,
"onPointerMove": () => {
          if (activeIndex !== index) setActiveIndex(index);
        },
"onPointerDown": (event) => event.preventDefault(),
"onClick": () => select(option)
})}
      >
        <span data-scope="combobox" data-part="item-text" data-truncate="" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-item-text">
          <MatchedText label={option.label} match={option.match} />
        </span>
        <span data-scope="combobox" data-part="item-indicator" aria-hidden="true" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-item-indicator">
          {selected && <Check size={16} />}
        </span>
      </div>
    );
  }

  const suggested = entries.filter((entry) => entry.group === "suggested");
  const custom = entries.filter((entry) => entry.group === "custom");
  const group = (label: string | undefined, rows: ComboboxOption[], key: string) =>
    rows.length === 0 ? null : (
      <div
        key={key}
        role="group"
        aria-label={label}
        data-scope="combobox"
        data-part="group" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-group"
      >
        {label !== undefined && (
          <span data-scope="combobox" data-part="group-label" aria-hidden="true" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-group-label">
            {label}
          </span>
        )}
        {rows.map((entry) => optionRow(entry, entries.indexOf(entry)))}
      </div>
    );

  const list = (
    <div
      {...anatomyProps("div", {
...((staticSpecimen
        ? { "data-side": "bottom" as const, "data-align": "start" as const, "data-positioned": "" }
        : floating.positionerProps)),
"data-scope": "combobox",
"data-part": "positioner",
"data-static": staticSpecimen ? "" : undefined
})}
    >
      <div
        id={listId}
        role="listbox"
        aria-describedby={announcementId}
        data-scope="combobox"
        data-part="content"
        data-state="open"
        data-status={staticSpecimen ? "open" : floating.status}
        data-side={staticSpecimen ? "bottom" : floating.side}
        data-align={staticSpecimen ? "start" : floating.align} className="hub-has-scope hub-scope-combobox hub-has-part hub-part-content"
      >
        <div data-scope="combobox" data-part="viewport" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-viewport">
          {group(suggestedLabel, suggested, "suggested")}
          {group(customLabel, custom, "custom")}
        </div>
      </div>
    </div>
  );

  return (
    <div
      ref={rootRef}
      data-scope="combobox"
      data-part="root"
      data-state={listShown ? "open" : "closed"}
      data-disabled={disabled ? "" : undefined}
      className={anatomyClass("combobox", "root", className)}
    >
      <div data-scope="combobox" data-part="control" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-control">
        <input
          {...props}
          ref={(element) => {
            inputRef.current = element;
            floating.refs.setReference(element);
            if (typeof forwardedRef === "function") forwardedRef(element);
            else if (forwardedRef !== null) forwardedRef.current = element;
          }}
          {...anatomyProps("input", {
"id": inputId,
"value": draftValue,
"disabled": disabled,
"role": "combobox",
"autoComplete": "off",
"spellCheck": false,
"aria-autocomplete": "list",
"aria-expanded": listShown,
"aria-controls": listShown ? listId : undefined,
"aria-activedescendant": listShown && activeIndex >= 0 ? `${listId}-option-${activeIndex}` : undefined,
"data-scope": "combobox",
"data-part": "input",
"data-invalid": props["aria-invalid"] === true || props["aria-invalid"] === "true" ? "" : undefined,
"onBlur": (event) => {
            onBlur?.(event);
            requestAnimationFrame(() => {
              if (!rootRef.current?.contains(document.activeElement)) leave();
            });
          },
"onChange": (event) => {
            updateDraft(event.target.value, "input");
            openList();
            setActiveIndex(0);
          },
"onFocus": (event) => {
            openList();
            onFocus?.(event);
          },
"onKeyDown": (event) => {
            if (isImeKey(event.nativeEvent)) {
              onKeyDown?.(event);
              return;
            }
            if (event.key === "ArrowDown" && event.altKey) {
              event.preventDefault();
              openList(false);
            } else if (event.key === "ArrowUp" && event.altKey) {
              event.preventDefault();
              setOpen(false);
            } else if (event.key === "ArrowDown") {
              // A closed list opens on its first option; Home and End stay the caret's.
              event.preventDefault();
              if (!listShown) {
                openList();
                setActiveIndex(0);
              } else {
                setActiveIndex((index) => Math.min(index + 1, entries.length - 1));
              }
            } else if (event.key === "ArrowUp") {
              event.preventDefault();
              if (!listShown) {
                openList();
                setActiveIndex(0);
              } else {
                setActiveIndex((index) => Math.max(index - 1, 0));
              }
            } else if (event.key === "Enter" && listShown && entries[activeIndex] !== undefined) {
              event.preventDefault();
              select(entries[activeIndex]);
            } else if (event.key === "Tab" && listShown) {
              leave();
            }
            onKeyDown?.(event);
          }
})}
        />
        <button
          type="button"
          tabIndex={-1}
          aria-label={triggerLabel}
          aria-expanded={listShown}
          aria-controls={listShown ? listId : undefined}
          disabled={disabled}
          data-scope="combobox"
          data-part="trigger"
          onPointerDown={(event) => event.preventDefault()}
          onClick={() => {
            if (open) cancelDraft();
            else {
              openList();
              inputRef.current?.focus({ preventScroll: true });
            }
          }} className="hub-has-scope hub-scope-combobox hub-has-part hub-part-trigger"
        >
          <ChevronDown aria-hidden="true" size={16} />
        </button>
      </div>
      <span id={announcementId} data-scope="combobox" data-part="status" aria-live="polite" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-status">
        {open && optionCountLabel !== undefined ? optionCountLabel(entries.length) : ""}
      </span>
      {staticSpecimen ? listShown && list : floating.mounted && <FloatingPortal root={root}>{list}</FloatingPortal>}
    </div>
  );
});
