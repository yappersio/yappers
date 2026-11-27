import { forwardRef, useEffect, useId, useRef, useState } from "react";
import { Check, ChevronDown } from "lucide-react";
import { isImeKey } from "../shared/ui/composite/sendMorphModel";
import { foldForMatch, matchRange, type HubComboboxProps } from "../shared/ui/primitive/HubCombobox";
import { anatomyClass } from "../shared/ui/anatomy";
import { MobileSelectionSheet } from "./MobileSelectionSheet";
import { mobileHaptic } from "./mobileHaptic";

export const MobileCombobox = forwardRef<HTMLInputElement, HubComboboxProps>(function MobileCombobox({ options, triggerLabel, value, defaultValue, suggestedLabel, customLabel,
  clearValueLabel, useCustomLabel, optionCountLabel, onDraftChange, onValueChange, disabled, readOnly, defaultOpen = false, portal: _portal,
  onFocus, onBlur, onKeyDown, onClick, className, id, ...props }, forwardedRef) {
  const generated = useId();
  const inputId = id ?? `${generated}-input`;
  const sheetId = `${generated}-sheet`;
  const listId = `${generated}-list`;
  const input = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(defaultOpen);
  const [localValue, setLocalValue] = useState(defaultValue ?? "");
  const committed = value === undefined ? localValue : value;
  const [draft, setDraft] = useState(committed);
  const [active, setActive] = useState(0);
  useEffect(() => { if (!open) setDraft(committed); }, [committed, open]);
  useEffect(() => { if (disabled || readOnly) setOpen(false); }, [disabled, readOnly]);
  function update(next: string, reason: "input" | "restore" | "select") { setDraft(next); onDraftChange?.(next, reason); }
  function close() { update(committed, "restore"); setOpen(false); }
  function show() { if (!disabled && !readOnly) { setDraft(committed); setActive(0); setOpen(true); } }
  function select(next: string) { mobileHaptic("toggle"); if (value === undefined) setLocalValue(next); update(next, "select"); onValueChange?.(next); setOpen(false); }
  const query = draft.trim();
  const entries = options.filter((option) => query === "" || matchRange(option, query) !== null).map((option) => ({ value: option, label: option, group: "suggested" }));
  if (query && !options.some((option) => foldForMatch(option).folded === foldForMatch(query).folded)) entries.push({ value: query, label: useCustomLabel?.(query) ?? query, group: "custom" });
  else if (!query && committed.trim() && clearValueLabel !== undefined) entries.push({ value: "", label: clearValueLabel, group: "custom" });
  const activeIndex = Math.min(active, Math.max(0, entries.length - 1));
  return <div data-scope="combobox" data-part="root" data-state={open ? "open" : "closed"} data-disabled={disabled ? "" : undefined} className={anatomyClass("combobox", "root", className)}>
    <div data-scope="combobox" data-part="control" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-control mobile-selection-trigger">
      <input {...props} id={inputId} ref={(node) => { input.current = node; if (typeof forwardedRef === "function") forwardedRef(node); else if (forwardedRef) forwardedRef.current = node; }}
        value={committed} readOnly disabled={disabled} aria-haspopup="dialog" aria-expanded={open} aria-controls={open ? sheetId : undefined}
        data-scope="combobox" data-part="input" data-invalid={props["aria-invalid"] === true || props["aria-invalid"] === "true" ? "" : undefined} className="hub-has-scope hub-scope-combobox hub-has-part hub-part-input mobile-selection-trigger"
        onFocus={onFocus} onBlur={onBlur} onClick={(event) => { show(); onClick?.(event); }} onKeyDown={(event) => { if (event.key === "Enter" || event.key === " " || event.key === "ArrowDown") { event.preventDefault(); show(); } onKeyDown?.(event); }} />
      <button type="button" aria-label={triggerLabel} aria-haspopup="dialog" aria-expanded={open} aria-controls={open ? sheetId : undefined} disabled={disabled || readOnly} onClick={show}
        data-scope="combobox" data-part="trigger" className="hub-has-scope hub-scope-combobox hub-has-part hub-part-trigger mobile-selection-trigger"><ChevronDown size={20} aria-hidden="true" /></button>
    </div>
    {open && <MobileSelectionSheet id={sheetId} label={triggerLabel} opener={input.current} onClose={close}>
      {committed && <p className="mobile-selection-current">{committed}</p>}
      <input {...props} id={`${generated}-search`} data-selection-search="" className="mobile-selection-search" aria-label={triggerLabel} role="combobox" aria-autocomplete="list" aria-expanded="true" aria-controls={listId}
        aria-activedescendant={entries[activeIndex] ? `${generated}-option-${activeIndex}` : undefined} value={draft} autoComplete="off" spellCheck={false}
        onChange={(event) => { update(event.target.value, "input"); setActive(0); }} onKeyDown={(event) => {
          if (isImeKey(event.nativeEvent)) return;
          if (event.key === "ArrowDown" || event.key === "ArrowUp") { event.preventDefault(); const next = Math.min(Math.max(activeIndex + (event.key === "ArrowDown" ? 1 : -1), 0), Math.max(0, entries.length - 1)); setActive(next); document.getElementById(`${generated}-option-${next}`)?.scrollIntoView({ block: "nearest" }); }
          else if (event.key === "Enter" && entries[activeIndex]) { event.preventDefault(); select(entries[activeIndex].value); }
          onKeyDown?.(event);
        }} />
      <span className="hub-scope-combobox hub-part-status" aria-live="polite">{optionCountLabel?.(entries.length)}</span>
      <div id={listId} className="mobile-menu-viewport" role="listbox" aria-label={triggerLabel}>
        {entries.map((entry, index) => <div key={`${entry.group}-${entry.value}`}>
          {(index === 0 || entries[index - 1]?.group !== entry.group) && (entry.group === "suggested" ? suggestedLabel : customLabel) && <p className="mobile-menu-group">{entry.group === "suggested" ? suggestedLabel : customLabel}</p>}
          <button type="button" id={`${generated}-option-${index}`} role="option" aria-selected={foldForMatch(entry.value).folded === foldForMatch(committed.trim()).folded} className="mobile-menu-row" onClick={() => select(entry.value)}>
            <span className="mobile-menu-text">{entry.label}</span>{foldForMatch(entry.value).folded === foldForMatch(committed.trim()).folded && <Check size={20} aria-hidden="true" />}
          </button>
        </div>)}
      </div>
    </MobileSelectionSheet>}
  </div>;
});
