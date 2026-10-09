import { memo } from "react";

import { GameIconSvg } from "../icons/game/GameIcon";
import type { GameIconDef } from "../icons/game/types";

const ICON_SIZE = 24;

export interface IconOptionProps {
  id: string;
  def: GameIconDef;
  displayName?: string;
  selected: boolean;
  /** Whether this option holds the grid's one tab stop. */
  tabStop: boolean;
  onPick(id: string): void;
  onFocusOption(id: string, name: string): void;
  onHint(name: string): void;
  onBlurOption(): void;
}

/**
 * One cell of the icon grid: a button with the `option` role, named after the icon. Memoised, and
 * the picker hands every cell the same handlers, so choosing or hovering an icon re-renders only
 * the cells whose own props change, never the other two hundred.
 */
export const IconOption = memo(function IconOption({
  id,
  def,
  displayName = def.name,
  selected,
  tabStop,
  onPick,
  onFocusOption,
  onHint,
  onBlurOption,
}: IconOptionProps) {
  return (
    <button
      type="button"
      role="option"
      aria-selected={selected}
      aria-label={displayName}
      tabIndex={tabStop ? 0 : -1}
      data-scope="icon-picker"
      data-part="option"
      data-value={id}
      data-state={selected ? "checked" : "unchecked"}
      onClick={() => onPick(id)}
      onFocus={() => onFocusOption(id, displayName)}
      onBlur={onBlurOption}
      onPointerEnter={() => onHint(displayName)}
      className="hub-has-scope hub-scope-icon-picker hub-has-part hub-part-option"
    >
      <GameIconSvg id={id} def={def} size={ICON_SIZE} />
    </button>
  );
});
