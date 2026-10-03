import "./roleLook.css";

import { Ban } from "lucide-react";
import { useId, type CSSProperties } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import type { HubFieldControlProps } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import {
  ROLE_COLOR_PALETTE,
  readRoleColorDraft,
  roleColorCss,
  roleColorText,
} from "./roleColor";

/**
 * The role form's colour control, a `HubField`'s control: "No colour", the palette's swatches as
 * one radio group, and a custom hex field. The text of the hex field is the whole state
 * (`readRoleColorDraft` says what it means): a swatch writes its colour's hex there, "No colour"
 * empties it, and a swatch is checked while the text names its colour. Text that is not a colour
 * marks the field invalid (`aria-invalid`, from the field) and is the owner's to fix -- the form
 * does not save it.
 */
export function ScopedRoleColorField({
  id,
  "aria-labelledby": labelledBy,
  "aria-describedby": describedBy,
  "aria-invalid": invalid,
  text,
  onTextChange,
  onBlur,
  disabled = false,
}: HubFieldControlProps & {
  /** The custom colour field's text; a swatch or "No colour" rewrites it. */
  text: string;
  onTextChange(text: string): void;
  /** The custom field was left: the form shows its error from now on. */
  onBlur?(): void;
  disabled?: boolean;
}) {
  const { messages } = useI18n();
  const words = messages.roleLooks;
  const group = useId();
  const draft = readRoleColorDraft(text);
  const color = draft.kind === "color" ? draft.color : null;
  const none = draft.kind === "none";

  return (
    <div
      id={id}
      role="group"
      aria-labelledby={labelledBy}
      aria-describedby={describedBy}
      data-scope="role-color"
      data-part="root"
      className="hub-has-scope hub-scope-role-color hub-has-part hub-part-root"
    >
      <div
        role="radiogroup"
        aria-label={words.colorLabel}
        data-scope="role-color"
        data-part="swatches"
        className="hub-has-scope hub-scope-role-color hub-has-part hub-part-swatches"
      >
        <label
          data-scope="role-color"
          data-part="swatch"
          data-none=""
          data-state={none ? "checked" : "unchecked"}
          data-disabled={disabled ? "" : undefined}
          className="hub-has-scope hub-scope-role-color hub-has-part hub-part-swatch"
        >
          <input
            type="radio"
            name={group}
            checked={none}
            disabled={disabled}
            aria-label={words.colorNone}
            data-scope="role-color"
            data-part="swatch-input"
            onChange={() => onTextChange("")}
            className="hub-has-scope hub-scope-role-color hub-has-part hub-part-swatch-input"
          />
          <span data-scope="role-color" data-part="swatch-fill" aria-hidden="true"
            className="hub-has-scope hub-scope-role-color hub-has-part hub-part-swatch-fill"
          >
            <Ban size={16} />
          </span>
        </label>
        {ROLE_COLOR_PALETTE.map((swatch) => {
          const checked = color === swatch.color;
          return (
            <label
              key={swatch.id}
              data-scope="role-color"
              data-part="swatch"
              data-state={checked ? "checked" : "unchecked"}
              data-disabled={disabled ? "" : undefined}
              className="hub-has-scope hub-scope-role-color hub-has-part hub-part-swatch"
            >
              <input
                type="radio"
                name={group}
                checked={checked}
                disabled={disabled}
                aria-label={words.colorName(swatch.id)}
                data-scope="role-color"
                data-part="swatch-input"
                onChange={() => onTextChange(roleColorText(swatch.color))}
                className="hub-has-scope hub-scope-role-color hub-has-part hub-part-swatch-input"
              />
              <span
                data-scope="role-color"
                data-part="swatch-fill"
                style={{ "--swatch": roleColorCss(swatch.color) } as CSSProperties}
                aria-hidden="true"
                className="hub-has-scope hub-scope-role-color hub-has-part hub-part-swatch-fill"
              />
            </label>
          );
        })}
      </div>
      <HubTextField
        value={text}
        maxLength={7}
        disabled={disabled}
        placeholder={words.colorCustomPlaceholder}
        aria-label={words.colorCustomLabel}
        aria-invalid={invalid}
        leading={
          <span
            data-scope="role-color"
            data-part="chip"
            style={
              color === null ? undefined : ({ "--swatch": roleColorCss(color) } as CSSProperties)
            }
            aria-hidden="true"
            className="hub-has-scope hub-scope-role-color hub-has-part hub-part-chip"
          />
        }
        onChange={(event) => onTextChange(event.target.value)}
        onBlur={onBlur}
      />
    </div>
  );
}
