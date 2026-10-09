import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { Check, ChevronsUpDown, TriangleAlert } from "lucide-react";
import type { HubSelectProps } from "../shared/ui/overlay/HubSelect";
import { closedSelectKey, openSelectKey, EMPTY_TYPEAHEAD } from "../shared/ui/overlay/selectModel";
import { MobileSelectionSheet } from "./MobileSelectionSheet";
import { mobileHaptic } from "./mobileHaptic";

export function MobileSelect({ label, labelVisibility, value, onValueChange, options, placeholder, size = "md", stale,
  disabled, readOnly, invalid, loading, loadingLabel, emptyLabel, describedBy, id, onOpenChange, defaultOpen = false }: HubSelectProps) {
  const generated = useId();
  const triggerId = id ?? `${generated}-trigger`;
  const listId = `${generated}-list`;
  const labelId = `${generated}-label`;
  const sheetId = `${generated}-sheet`;
  const trigger = useRef<HTMLButtonElement>(null);
  const typeahead = useRef(EMPTY_TYPEAHEAD);
  const selectedIndex = options.findIndex((option) => option.value === value);
  const [highlighted, setHighlighted] = useState(selectedIndex);
  const [open, setOpenState] = useState(defaultOpen);
  const inert = disabled || readOnly;
  const selected = options[selectedIndex];
  function setOpen(next: boolean) { if (next !== open) { setOpenState(next); onOpenChange?.(next); } }
  useLayoutEffect(() => { if (open && inert) setOpen(false); }, [open, inert]);
  function commit(index: number) {
    const option = options[index];
    if (!option || option.disabled || loading) return;
    mobileHaptic("toggle");
    if (option.value !== value) onValueChange(option.value);
    setOpen(false);
  }
  function onKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (inert) return;
    const focused = document.activeElement?.getAttribute("data-selection-index");
    const current = focused === null || focused === undefined ? highlighted : Number(focused);
    const result = open ? openSelectKey(options, event, current, typeahead.current, performance.now(), new Intl.Collator(document.documentElement.lang || undefined, { sensitivity: "base" }))
      : closedSelectKey(options, event, selectedIndex, typeahead.current, performance.now(), new Intl.Collator(document.documentElement.lang || undefined, { sensitivity: "base" }));
    typeahead.current = result.typeahead;
    if (result.handled) event.preventDefault();
    const action = result.action;
    if (action.type === "open" || action.type === "highlight") {
      setHighlighted(action.highlighted);
      if (action.type === "open") setOpen(true);
      else document.getElementById(`${generated}-option-${action.highlighted}`)?.focus();
    } else if (action.type === "commit") commit(action.index);
    else if (action.type === "close") setOpen(false);
  }
  return <div data-scope="select" data-part="root" data-size={size} className="hub-has-scope hub-scope-select hub-has-part hub-part-root">
    <span id={labelId} data-scope="select" data-part="label" data-visibility={labelVisibility === "hidden" ? "hidden" : undefined} className="hub-has-scope hub-scope-select hub-has-part hub-part-label">{label}</span>
    <button ref={trigger} id={triggerId} type="button" aria-haspopup="dialog" aria-expanded={open} aria-controls={open ? sheetId : undefined} aria-labelledby={labelId} aria-describedby={describedBy}
      aria-invalid={invalid || undefined} aria-readonly={readOnly || undefined} disabled={disabled} data-scope="select" data-part="trigger" data-size={size} data-state={open ? "open" : "closed"}
      data-placeholder={!selected && !stale ? "" : undefined} data-disabled={disabled ? "" : undefined} data-readonly={readOnly ? "" : undefined} data-invalid={invalid ? "" : undefined}
      className="hub-has-scope hub-scope-select hub-has-part hub-part-trigger mobile-selection-trigger" onKeyDown={onKeyDown} onClick={() => { if (!inert) { setHighlighted(selectedIndex); setOpen(!open); } }}>
      <span data-scope="select" data-part="value-icon" className="hub-has-scope hub-scope-select hub-has-part hub-part-value-icon" aria-hidden="true">{stale ? <TriangleAlert size={16} /> : selected?.leading}</span>
      <span data-scope="select" data-part="value" className="hub-has-scope hub-scope-select hub-has-part hub-part-value">{stale?.label ?? selected?.labelNode ?? selected?.label ?? placeholder}{stale && <small>{stale.description}</small>}</span>
      <ChevronsUpDown aria-hidden="true" size={16} />
    </button>
    {open && <MobileSelectionSheet id={sheetId} label={label} opener={trigger.current} onClose={() => setOpen(false)}>
      <div id={listId} className="mobile-menu-viewport" role="listbox" aria-label={label} aria-busy={loading || undefined}>
        {loading ? <p role="status">{loadingLabel}</p> : options.length === 0 ? <p>{emptyLabel}</p> : options.map((option, index) => <div key={option.value}>
          {option.group && (index === 0 || options[index - 1]?.group !== option.group) && <p className="mobile-menu-group">{option.group}</p>}
          <button type="button" id={`${generated}-option-${index}`} role="option" aria-selected={index === selectedIndex} aria-disabled={option.disabled || undefined} disabled={option.disabled}
            data-selection-index={index} className="mobile-menu-row" onFocus={() => setHighlighted(index)} onKeyDown={onKeyDown} onClick={() => commit(index)}>
            {option.leading && <span className="mobile-menu-icon" aria-hidden="true">{option.leading}</span>}<span className="mobile-menu-text">{option.labelNode ?? option.label}{option.description && <small>{option.description}</small>}</span>{index === selectedIndex && <Check size={20} aria-hidden="true" />}
          </button>
        </div>)}
      </div>
    </MobileSelectionSheet>}
  </div>;
}
