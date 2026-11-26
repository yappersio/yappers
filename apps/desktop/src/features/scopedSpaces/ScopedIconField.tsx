import "./roleLook.css";

import { Ban } from "lucide-react";
import { useId, useRef, useState } from "react";
import { useI18n } from "../../i18n/I18nProvider";

import { GameIcon } from "../../shared/ui/icons/game/GameIcon";
import { gameIconDef, useGameIcons } from "../../shared/ui/icons/game/registry";
import { iconDisplayName } from "../../shared/ui/icons/game/displayName";
import { IconPicker } from "../../shared/ui/iconPicker/IconPicker";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import type { HubFieldControlProps } from "../../shared/ui/primitive/HubField";

/** The words one icon field says; a role's badge and a channel's icon each bring their own. */
export interface ScopedIconFieldWords {
  /** The name of "no icon" in the summary ("No badge"). */
  none: string;
  choose: string;
  change: string;
  remove: string;
  /** Said when the chosen id is not in the library any more. */
  missing: string;
}

/**
 * One icon of the fantasy library, or none, as a `HubField`'s control (test round 1, T10 and T19):
 * the chosen icon with its name and Change and Remove, and the icon picker (`IconPicker`) under
 * them on demand. Choosing an icon, or none, closes the picker and returns focus to Change. An id
 * the library no longer has (a role or channel from a newer set) is kept until the owner picks
 * another or removes it, and the field says so; nothing is dropped behind their back.
 */
export function ScopedIconField({
  id,
  "aria-labelledby": labelledBy,
  "aria-describedby": describedBy,
  value,
  onValueChange,
  words,
  disabled = false,
}: HubFieldControlProps & {
  value: string | null;
  onValueChange(value: string | null): void;
  words: ScopedIconFieldWords;
  disabled?: boolean;
}) {
  const load = useGameIcons();
  const { messages } = useI18n();
  const [open, setOpen] = useState(false);
  const toggle = useRef<HTMLButtonElement>(null);
  const pickerId = useId();
  const def = value !== null && load.status === "ready" ? gameIconDef(load.icons, value) : null;
  const missing = value !== null && load.status === "ready" && def === null;

  function pick(next: string | null) {
    onValueChange(next);
    setOpen(false);
    toggle.current?.focus();
  }

  return (
    <div
      id={id}
      role="group"
      aria-labelledby={labelledBy}
      aria-describedby={describedBy}
      data-scope="icon-field"
      data-part="root"
      className="hub-has-scope hub-scope-icon-field hub-has-part hub-part-root"
    >
      <div data-scope="icon-field" data-part="summary"
        className="hub-has-scope hub-scope-icon-field hub-has-part hub-part-summary"
      >
        <span data-scope="icon-field" data-part="preview" aria-hidden="true"
          className="hub-has-scope hub-scope-icon-field hub-has-part hub-part-preview"
        >
          {value === null || missing ? <Ban size={16} /> : <GameIcon id={value} size={22} />}
        </span>
        <span data-scope="icon-field" data-part="name"
          className="hub-has-scope hub-scope-icon-field hub-has-part hub-part-name"
        >
          {value === null ? words.none : (def !== null
            ? iconDisplayName(value, def, messages.iconPicker.names)
            : missing ? value : "")}
        </span>
        <HubButton
          ref={toggle}
          type="button"
          size="sm"
          variant="secondary"
          disabled={disabled}
          aria-expanded={open}
          aria-controls={pickerId}
          onClick={() => setOpen((shown) => !shown)}
        >
          {value === null ? words.choose : words.change}
        </HubButton>
        {value !== null && (
          <HubButton
            type="button"
            size="sm"
            variant="ghost"
            disabled={disabled}
            onClick={() => pick(null)}
          >
            {words.remove}
          </HubButton>
        )}
      </div>
      {missing && (
        <p data-scope="icon-field" data-part="notice" data-type="caption" role="status"
          className="hub-has-scope hub-scope-icon-field hub-has-part hub-part-notice"
        >
          {words.missing}
        </p>
      )}
      {/* The picker's search field sits inside the form: Enter there must not submit it. */}
      <div
        id={pickerId}
        hidden={!open}
        onKeyDown={(event) => {
          if (event.key === "Enter" && event.target instanceof HTMLInputElement) event.preventDefault();
        }}
      >
        {open && <IconPicker value={value} onValueChange={pick} allowNone />}
      </div>
    </div>
  );
}
