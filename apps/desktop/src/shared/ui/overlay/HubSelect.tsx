import { anatomyProps } from "../anatomy";
// Select (design-system 6.16): replaces every `<select>`. An APG select-only
// combobox: DOM focus stays on the trigger, the highlighted option is
// virtual focus, and `aria-selected` marks only the committed option. The
// list portals into the floating layer (or the enclosing dialog's root),
// never clipped by a scroller, and is registered with the layer stack.

import { FloatingPortal } from "@floating-ui/react";
import { Check, ChevronsUpDown, TriangleAlert } from "lucide-react";
import {
  Fragment,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";

import { HubTooltip } from "../primitive/HubTooltip";
import { useLayer } from "./layerStack";
import {
  EMPTY_TYPEAHEAD,
  closedSelectKey,
  openSelectKey,
  type SelectKeyResult,
  type Typeahead,
} from "./selectModel";
import { useHubFloating } from "./useHubFloating";
import { useLayerRoot } from "./useLayerRoot";
import { isMobileRuntime } from "../../platform/mobileRuntime";
import { MobileSelect } from "../../../mobile/MobileSelect";

export interface SelectOption {
  value: string;
  /** What typeahead matches, and the option's name. */
  label: string;
  /**
   * The rendered label, in the list and the trigger, for markup a string
   * cannot carry: the English experience name inside a translated look name
   * marked `lang="en"` (D14). It must render the same text as `label`: the
   * option's accessible name comes from the rendered text, while typeahead
   * matches `label`.
   */
  labelNode?: ReactNode;
  description?: string;
  /** A leading swatch, preview or icon, shown in the option and, when committed, in the trigger. */
  leading?: ReactNode;
  disabled?: boolean;
  /** Consecutive options with the same group form one labelled group ("By day", "At night"). */
  group?: string;
}

export interface HubSelectProps {
  /** The visible label (hidden visually with `labelVisibility="hidden"`, still the accessible name). */
  label: string;
  labelVisibility?: "visible" | "hidden";
  value: string | null;
  onValueChange(value: string): void;
  options: readonly SelectOption[];
  /** Shown while no value is committed. */
  placeholder: string;
  size?: "sm" | "md" | "lg";
  /**
   * The committed value is no longer offered (an unplugged microphone): the
   * trigger keeps showing `label` with a warning icon and `description`,
   * never switching silently.
   */
  stale?: { label: string; description: string };
  /** `"match"`: the list is exactly as wide as the trigger; by default at least as wide. */
  width?: "match";
  disabled?: boolean;
  readOnly?: boolean;
  invalid?: boolean;
  /** Options are loading: three skeleton rows reserve the height; `loadingLabel` names them. */
  loading?: boolean;
  loadingLabel?: string;
  /** Shown when there are no options ("No options", common catalog). */
  emptyLabel?: string;
  describedBy?: string;
  id?: string;
  onOpenChange?(open: boolean): void;
  defaultOpen?: boolean;
  /**
   * `false` renders the list in place as a static specimen (markup tests,
   * galleries): not positioned and not registered with the layer stack.
   */
  portal?: boolean;
}

type Row =
  | { kind: "group"; label: string; items: { option: SelectOption; index: number }[] }
  | { kind: "item"; option: SelectOption; index: number };

function groupRows(options: readonly SelectOption[]): Row[] {
  const rows: Row[] = [];
  options.forEach((option, index) => {
    if (option.group === undefined) {
      rows.push({ kind: "item", option, index });
      return;
    }
    const last = rows.at(-1);
    if (last?.kind === "group" && last.label === option.group) last.items.push({ option, index });
    else rows.push({ kind: "group", label: option.group, items: [{ option, index }] });
  });
  return rows;
}

function collator(): Intl.Collator {
  return new Intl.Collator(document.documentElement.lang || undefined, { sensitivity: "base" });
}

const SKELETON_ROWS = [0, 1, 2];

export function HubSelect(props: HubSelectProps) {
  return isMobileRuntime() && props.portal !== false ? <MobileSelect {...props} /> : <DesktopHubSelect {...props} />;
}

function DesktopHubSelect({
  label,
  labelVisibility = "visible",
  value,
  onValueChange,
  options,
  placeholder,
  size = "md",
  stale,
  width,
  disabled = false,
  readOnly = false,
  invalid = false,
  loading = false,
  loadingLabel,
  emptyLabel,
  describedBy,
  id,
  onOpenChange,
  defaultOpen = false,
  portal = true,
}: HubSelectProps) {
  const generatedId = useId();
  const triggerId = id ?? `${generatedId}-trigger`;
  const labelId = `${generatedId}-label`;
  const listId = `${generatedId}-list`;
  const optionId = (index: number) => `${generatedId}-option-${index}`;
  const staticSpecimen = !portal;
  const [open, setOpenState] = useState(defaultOpen);
  const selectedIndex = options.findIndex((option) => option.value === value);
  const [highlighted, setHighlighted] = useState(selectedIndex);
  const typeahead = useRef<Typeahead>(EMPTY_TYPEAHEAD);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const keyboardHighlight = useRef(false);
  /** A key already opened or closed the list; the click its activation may fire is ignored. */
  const keyActivated = useRef(false);
  const lastPointer = useRef("");
  const root = useLayerRoot("floating");
  const selected = selectedIndex >= 0 ? options[selectedIndex] : undefined;
  const hasLeading = options.some((option) => option.leading !== undefined);
  const inert = disabled || readOnly;

  function setOpen(next: boolean) {
    if (next === open) return;
    setOpenState(next);
    onOpenChange?.(next);
  }

  const floating = useHubFloating("select", {
    open: open && !staticSpecimen,
    onOpenChange: (next) => setOpen(next),
    width,
  });

  useLayer(open && !staticSpecimen, {
    kind: "select",
    element: () => floating.refs.floating.current,
    inside: (target) => triggerRef.current?.contains(target) ?? false,
    onDismiss: () => setOpen(false),
    opener: triggerRef.current,
  });

  // A select that becomes disabled or read-only while open closes.
  useLayoutEffect(() => {
    if (open && inert && !staticSpecimen) setOpen(false);
  });

  // Before the first paint of an opening, the selected option is centred in view.
  useLayoutEffect(() => {
    if (!floating.mounted || floating.status !== "initial") return;
    const viewport = viewportRef.current;
    const item = selectedIndex >= 0 ? document.getElementById(optionId(selectedIndex)) : null;
    if (viewport === null || item === null) return;
    viewport.scrollTop = item.offsetTop - viewport.clientHeight / 2 + item.offsetHeight / 2;
  });

  // Keyboard moves keep the highlighted option in view; pointer hover never scrolls.
  useLayoutEffect(() => {
    if (!open || !keyboardHighlight.current || highlighted < 0) return;
    keyboardHighlight.current = false;
    document.getElementById(optionId(highlighted))?.scrollIntoView({ block: "nearest" });
  });

  function commit(index: number) {
    const option = options[index];
    setOpen(false);
    if (option === undefined || option.disabled === true) return;
    if (option.value !== value) onValueChange(option.value);
  }

  function apply(result: SelectKeyResult) {
    typeahead.current = result.typeahead;
    const { action } = result;
    switch (action.type) {
      case "open":
        keyboardHighlight.current = true;
        setHighlighted(action.highlighted);
        setOpen(true);
        return;
      case "highlight":
        keyboardHighlight.current = true;
        setHighlighted(action.highlighted);
        return;
      case "commit":
        commit(action.index);
        return;
      case "close":
        setOpen(false);
        return;
      case "none":
        return;
    }
  }

  function onKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (inert || staticSpecimen) return;
    const now = performance.now();
    const result = open
      ? openSelectKey(options, event, highlighted, typeahead.current, now, collator())
      : closedSelectKey(options, event, selectedIndex, typeahead.current, now, collator());
    if (result.handled) event.preventDefault();
    if (event.key === "Enter" || event.key === " ") keyActivated.current = true;
    apply(result);
  }

  const showsContent = staticSpecimen ? open : floating.mounted;
  const valueNode = stale?.label ?? (selected === undefined ? placeholder : (selected.labelNode ?? selected.label));
  const placeholderShown = stale === undefined && selected === undefined;

  const item = (option: SelectOption, index: number) => (
    <div
      key={option.value}
      id={optionId(index)}
      role="option"
      data-scope="select"
      data-part="item"
      data-value={option.value}
      aria-selected={index === selectedIndex}
      aria-disabled={option.disabled === true || undefined}
      data-selected={index === selectedIndex ? "" : undefined}
      data-highlighted={index === highlighted ? "" : undefined}
      data-disabled={option.disabled === true ? "" : undefined}
      onPointerMove={() => {
        if (option.disabled !== true && highlighted !== index) setHighlighted(index);
      }}
      onPointerUp={(event) => {
        if (event.button === 0 && option.disabled !== true) commit(index);
      }} className="hub-has-scope hub-scope-select hub-has-part hub-part-item"
    >
      {hasLeading && (
        <span data-scope="select" data-part="item-icon" aria-hidden="true" className="hub-has-scope hub-scope-select hub-has-part hub-part-item-icon">
          {option.leading}
        </span>
      )}
      <span data-scope="select" data-part="item-text" className="hub-has-scope hub-scope-select hub-has-part hub-part-item-text">
        <span data-scope="select" data-part="item-label" data-truncate="" className="hub-has-scope hub-scope-select hub-has-part hub-part-item-label">
          {option.labelNode ?? option.label}
        </span>
        {option.description !== undefined && (
          <span data-scope="select" data-part="item-description" className="hub-has-scope hub-scope-select hub-has-part hub-part-item-description">
            {option.description}
          </span>
        )}
      </span>
      <span data-scope="select" data-part="item-indicator" aria-hidden="true" className="hub-has-scope hub-scope-select hub-has-part hub-part-item-indicator">
        {index === selectedIndex && <Check size={16} />}
      </span>
    </div>
  );

  const content = (
    <div
      {...anatomyProps("div", {
...((staticSpecimen ? { "data-side": "bottom", "data-align": "start", "data-positioned": "" } : floating.positionerProps)),
"data-scope": "select",
"data-part": "positioner",
"data-width": width,
"data-static": staticSpecimen ? "" : undefined
})}
    >
      <div
        id={listId}
        role="listbox"
        aria-labelledby={labelId}
        aria-busy={loading || undefined}
        data-scope="select"
        data-part="content"
        data-state="open"
        data-status={staticSpecimen ? "open" : floating.status}
        data-side={staticSpecimen ? "bottom" : floating.side}
        data-align={staticSpecimen ? "start" : floating.align}
        data-icons={hasLeading ? "" : undefined}
        tabIndex={-1}
        onPointerDown={(event) => event.preventDefault()} className="hub-has-scope hub-scope-select hub-has-part hub-part-content"
      >
        <div ref={viewportRef} data-scope="select" data-part="viewport" className="hub-has-scope hub-scope-select hub-has-part hub-part-viewport">
          {loading ? (
            <div data-scope="select" data-part="loading" aria-label={loadingLabel} className="hub-has-scope hub-scope-select hub-has-part hub-part-loading">
              {SKELETON_ROWS.map((row) => (
                <span key={row} data-scope="select" data-part="skeleton" aria-hidden="true" className="hub-has-scope hub-scope-select hub-has-part hub-part-skeleton" />
              ))}
            </div>
          ) : options.length === 0 ? (
            <div data-scope="select" data-part="empty" className="hub-has-scope hub-scope-select hub-has-part hub-part-empty">
              {emptyLabel}
            </div>
          ) : (
            groupRows(options).map((row, index) =>
              row.kind === "item" ? (
                item(row.option, row.index)
              ) : (
                <Fragment key={`group-${row.label}`}>
                  {index > 0 && <div data-scope="select" data-part="separator" role="separator" className="hub-has-scope hub-scope-select hub-has-part hub-part-separator" />}
                  <div role="group" aria-labelledby={`${listId}-group-${index}`} data-scope="select" data-part="group" className="hub-has-scope hub-scope-select hub-has-part hub-part-group">
                    <div id={`${listId}-group-${index}`} data-scope="select" data-part="group-label" className="hub-has-scope hub-scope-select hub-has-part hub-part-group-label">
                      {row.label}
                    </div>
                    {row.items.map((entry) => item(entry.option, entry.index))}
                  </div>
                </Fragment>
              ),
            )
          )}
        </div>
      </div>
    </div>
  );

  return (
    <div data-scope="select" data-part="root" data-size={size} data-stale={stale === undefined ? undefined : ""} className="hub-has-scope hub-scope-select hub-has-part hub-part-root">
      <span
        id={labelId}
        data-scope="select"
        data-part="label"
        data-visibility={labelVisibility === "hidden" ? "hidden" : undefined} className="hub-has-scope hub-scope-select hub-has-part hub-part-label"
      >
        {label}
      </span>
      {/* A clipped value shows in full in a truncation tooltip (design-system 6.16). */}
      <HubTooltip kind="truncation" content={valueNode} portal={!staticSpecimen}>
        <button
          ref={(node) => {
            triggerRef.current = node;
            floating.refs.setReference(node);
          }}
          id={triggerId}
          type="button"
          role="combobox"
          aria-haspopup="listbox"
          aria-expanded={open}
          aria-controls={open ? listId : undefined}
          aria-labelledby={labelId}
          aria-describedby={describedBy}
          aria-activedescendant={open && highlighted >= 0 ? optionId(highlighted) : undefined}
          aria-invalid={invalid || undefined}
          aria-readonly={readOnly || undefined}
          aria-disabled={disabled || undefined}
          disabled={disabled}
          data-scope="select"
          data-part="trigger"
          data-size={size}
          data-state={open ? "open" : "closed"}
          data-placeholder={placeholderShown ? "" : undefined}
          data-disabled={disabled ? "" : undefined}
          data-invalid={invalid ? "" : undefined}
          data-readonly={readOnly ? "" : undefined}
          data-stale={stale === undefined ? undefined : ""}
          onPointerDown={(event) => {
            lastPointer.current = event.pointerType;
            if (inert || staticSpecimen || event.button !== 0 || event.pointerType === "touch") return;
            event.preventDefault();
            triggerRef.current?.focus({ preventScroll: true });
            if (open) {
              setOpen(false);
              return;
            }
            setHighlighted(selectedIndex);
            setOpen(true);
          }}
          onClick={(event) => {
            // Touch taps and assistive-technology clicks; mouse presses were handled on
            // pointer down and keys in onKeyDown.
            if (keyActivated.current) {
              keyActivated.current = false;
              return;
            }
            if (inert || staticSpecimen || (event.detail !== 0 && lastPointer.current !== "touch")) return;
            setHighlighted(selectedIndex);
            setOpen(!open);
          }}
          onKeyDown={onKeyDown} className="hub-has-scope hub-scope-select hub-has-part hub-part-trigger"
        >
          <span data-scope="select" data-part="value-icon" aria-hidden="true" className="hub-has-scope hub-scope-select hub-has-part hub-part-value-icon">
            {stale !== undefined ? <TriangleAlert size={16} /> : selected?.leading}
          </span>
          <span data-scope="select" data-part="value" data-truncate="" data-placeholder={placeholderShown ? "" : undefined} className="hub-has-scope hub-scope-select hub-has-part hub-part-value">
            {valueNode}
            {stale !== undefined && (
              <span data-scope="select" data-part="value-description" className="hub-has-scope hub-scope-select hub-has-part hub-part-value-description">
                {stale.description}
              </span>
            )}
          </span>
          <span data-scope="select" data-part="indicator" aria-hidden="true" className="hub-has-scope hub-scope-select hub-has-part hub-part-indicator">
            <ChevronsUpDown size={16} />
          </span>
        </button>
      </HubTooltip>
      {showsContent &&
        (staticSpecimen ? content : <FloatingPortal root={root}>{content}</FloatingPortal>)}
    </div>
  );
}
