// The send-time setup form (ADR 0069): one control per field the Yapp declares, built from the
// existing field primitives. The dialog that owns it sends the values with the Yapp; the host
// checks them again against the bundle.

import { Minus, Plus } from "lucide-react";

import type { YappSetupField } from "../../bridge/yappSetupBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubRadioGroup } from "../../shared/ui/primitive/HubRadioGroup";
import { HubSegmented } from "../../shared/ui/primitive/HubSegmented";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubTextArea } from "../../shared/ui/primitive/HubTextArea";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";
import { setupLabel, setupProblems, type YappSetupDraft } from "./yappSetup";

function scope(part: string) {
  return {
    "data-scope": "yapp-setup",
    "data-part": part,
    className: `hub-has-scope hub-scope-yapp-setup hub-has-part hub-part-${part}`,
  } as const;
}

/** A segmented control holds a few short choices; more take a radio list. */
const SEGMENTED_CHOICES = 4;

export function YappSetupForm({
  fields,
  draft,
  onChange,
  disabled = false,
}: {
  fields: readonly YappSetupField[];
  draft: YappSetupDraft;
  onChange(draft: YappSetupDraft): void;
  disabled?: boolean;
}) {
  const { messages, locale } = useI18n();
  const text = messages.webxdc;
  const problems = setupProblems(fields, draft, text);

  function set(id: string, value: string | boolean | string[]) {
    onChange({ ...draft, [id]: value });
  }

  function control(field: YappSetupField, index: number) {
    const label = setupLabel(field, locale);
    const problem = problems[field.id] ?? null;
    const optional = field.required ? undefined : text.setupOptional;
    const value = draft[field.id];
    switch (field.type) {
      case "text":
      case "multiline": {
        const current = typeof value === "string" ? value : "";
        const counter = text.setupCounter([...current.trim()].length, field.maxLength);
        return (
          <HubField key={field.id} label={label} required={field.required} optionalLabel={optional} error={problem} counter={counter}>
            {field.type === "text"
              ? <HubTextField value={current} disabled={disabled} autoFocus={index === 0}
                  onChange={(event) => set(field.id, event.target.value)} />
              : <HubTextArea value={current} disabled={disabled} rowsMin={3} autoFocus={index === 0}
                  onChange={(event) => set(field.id, event.target.value)} />}
          </HubField>
        );
      }
      case "number":
        return (
          <HubField key={field.id} label={label} required={field.required} optionalLabel={optional} error={problem}
            description={text.setupNumberRange(field.min, field.max)}
          >
            <HubTextField value={typeof value === "string" ? value : ""} inputMode={field.integer ? "numeric" : "decimal"}
              disabled={disabled} autoFocus={index === 0} onChange={(event) => set(field.id, event.target.value)} />
          </HubField>
        );
      case "bool":
        return (
          <div key={field.id} {...scope("switch")}>
            <HubSwitch checked={value === true} disabled={disabled} label={label}
              onCheckedChange={(checked) => set(field.id, checked)} />
          </div>
        );
      case "choice": {
        const options = field.options.map((option) => ({ value: option.id, label: setupLabel(option, locale) }));
        const current = typeof value === "string" ? value : "";
        return field.options.length <= SEGMENTED_CHOICES && current !== ""
          ? (
            <HubField key={field.id} label={label} required={field.required} optionalLabel={optional}>
              <HubSegmented phone="select" label={label} value={current} options={options} disabled={disabled}
                onValueChange={(next) => set(field.id, next)} />
            </HubField>
          )
          : (
            <HubRadioGroup key={field.id} legend={label} options={options} value={current === "" ? null : current}
              disabled={disabled} onValueChange={(next) => set(field.id, next)} />
          );
      }
      case "list": {
        const rows = Array.isArray(value) ? value : [];
        const removable = rows.length > Math.max(1, field.minItems);
        return (
          <fieldset key={field.id} {...scope("list")}>
            <legend data-type="meta">{field.required ? label : `${label} · ${text.setupOptional}`}</legend>
            {rows.map((row, at) => (
              <div key={at} {...scope("list-row")}>
                <HubField label={text.setupItem(label, at + 1)} labelHidden
                  counter={text.setupCounter([...row.trim()].length, field.maxLength)}
                >
                  <HubTextField value={row} disabled={disabled}
                    onChange={(event) => set(field.id, rows.map((entry, index) => index === at ? event.target.value : entry))} />
                </HubField>
                {removable && (
                  <HubIconButton label={text.setupRemoveItem(label, at + 1)} disabled={disabled}
                    icon={<Minus size={18} aria-hidden="true" />}
                    onClick={() => set(field.id, rows.filter((_, index) => index !== at))} />
                )}
              </div>
            ))}
            {problem !== null && <p role="alert" data-type="meta" {...scope("list-error")}>{problem}</p>}
            {rows.length < field.maxItems && (
              <HubButton variant="ghost" size="sm" disabled={disabled} icon={<Plus size={16} aria-hidden="true" />}
                onClick={() => set(field.id, [...rows, ""])}
              >
                {text.setupAddItem}
              </HubButton>
            )}
          </fieldset>
        );
      }
    }
  }

  return (
    <div {...scope("form")}>
      <p data-type="meta" {...scope("intro")}>{text.setupIntro}</p>
      {fields.map(control)}
    </div>
  );
}
