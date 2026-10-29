import "./colorPicker.css";
import { Ban } from "lucide-react";
import { useId, type CSSProperties } from "react";
import { normalizeHex } from "../../format/color";
import { anatomyClass } from "../anatomy";
import type { HubFieldControlProps } from "./HubField";
import { HubTextField } from "./HubTextField";

interface ColorPickerProps extends HubFieldControlProps {
  text: string; onTextChange(text: string): void; onBlur?(): void; disabled?: boolean;
  swatches: readonly { value: string; label: string }[];
  label: string; customLabel: string; placeholder: string; noneLabel?: string;
}

export function HubColorPicker({ text, onTextChange, onBlur, disabled = false,
  swatches, label, customLabel, placeholder, noneLabel, id,
  "aria-labelledby": labelledBy, "aria-describedby": describedBy,
  "aria-invalid": invalid }: ColorPickerProps) {
  const group = useId(), color = normalizeHex(text);
  const options = noneLabel ? [{ value: "", label: noneLabel }, ...swatches] : swatches;
  const selected = color ?? (text.trim() === "#" ? "" : text.trim());
  return <div id={id} role="group" aria-labelledby={labelledBy} aria-describedby={describedBy}
    data-scope="role-color" data-part="root" className={anatomyClass("role-color", "root")}>
    <div role="radiogroup" aria-label={label} data-scope="role-color" data-part="swatches"
      className={anatomyClass("role-color", "swatches")}>
      {options.map(swatch => <label key={swatch.value} data-scope="role-color" data-part="swatch"
        data-none={swatch.value === "" ? "" : undefined} data-disabled={disabled ? "" : undefined}
        data-state={selected === swatch.value.toLowerCase() ? "checked" : "unchecked"}
        className={anatomyClass("role-color", "swatch")}>
        <input type="radio" name={group} checked={selected === swatch.value.toLowerCase()}
          disabled={disabled} aria-label={swatch.label} onChange={() => onTextChange(swatch.value)}
          data-scope="role-color" data-part="swatch-input"
          className={anatomyClass("role-color", "swatch-input")} />
        <span aria-hidden="true" style={{ "--swatch": swatch.value || undefined } as CSSProperties}
          data-scope="role-color" data-part="swatch-fill"
          className={anatomyClass("role-color", "swatch-fill")}>
          {swatch.value === "" && <Ban size={16} />}
        </span>
      </label>)}
    </div>
    <HubTextField value={text} maxLength={7} disabled={disabled} placeholder={placeholder}
      aria-label={customLabel} aria-invalid={invalid} aria-describedby={describedBy}
      leading={<span aria-hidden="true" style={{ "--swatch": color ?? undefined } as CSSProperties}
        data-scope="role-color" data-part="chip" className={anatomyClass("role-color", "chip")} />}
      onChange={event => onTextChange(event.target.value)} onBlur={onBlur} />
  </div>;
}
