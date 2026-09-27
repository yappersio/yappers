import { SmilePlus } from "lucide-react";
import { useRef, type KeyboardEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";

import { SCOPED_REACTION_PICKER, SCOPED_REACTION_PICKER_COLUMNS } from "./scopedReactionModel";

/** Where a picker's trigger sits: the message toolbar, or the end of the reaction bar. */
export type ScopedReactionPickerPlace = "toolbar" | "bar";

/** The grid index a key moves to from `index` (pure); null for any other key. */
export function reactionPickerMove(
  key: string,
  index: number,
  count: number,
  columns: number,
): number | null {
  const last = count - 1;
  switch (key) {
    case "ArrowRight":
      return Math.min(last, index + 1);
    case "ArrowLeft":
      return Math.max(0, index - 1);
    case "ArrowDown":
      return index + columns <= last ? index + columns : index;
    case "ArrowUp":
      return index - columns >= 0 ? index - columns : index;
    case "Home":
      return 0;
    case "End":
      return last;
    default:
      return null;
  }
}

/**
 * The reaction picker (design-system 6.25, the picker reactions own): a
 * popover of the common reactions in a grid of six columns. Arrow keys,
 * Home and End move between the emoji, Enter or Space picks one, which
 * closes the picker and returns focus to its trigger; Escape closes it.
 * The trigger is the toolbar's "Add reaction" icon button or the bar's
 * add chip, and takes the toolbar's roving `tabIndex`.
 */
export function ScopedReactionPicker({
  place,
  tabIndex,
  onPick,
  onOpenChange,
}: {
  place: ScopedReactionPickerPlace;
  tabIndex?: number;
  onPick(emoji: string): void;
  onOpenChange?(open: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);

  function move(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    const count = SCOPED_REACTION_PICKER.length;
    const next = reactionPickerMove(event.key, index, count, SCOPED_REACTION_PICKER_COLUMNS);
    if (next === null) return;
    event.preventDefault();
    buttons.current[next]?.focus();
  }

  return (
    <HubPopover
      label={text.reactionPickerLabel}
      size="sm"
      onOpenChange={onOpenChange}
      trigger={{
        render: (props) =>
          place === "toolbar" ? (
            <button
              {...props}
              tabIndex={tabIndex}
              className="hub-icon-button hub-icon-button-sm"
              data-scope="icon-button"
              data-part="root"
              data-size="sm"
              data-tone="neutral"
              data-action="react"
              aria-label={text.addReaction}
            >
              <span data-scope="icon-button" data-part="icon" aria-hidden="true">
                <SmilePlus />
              </span>
            </button>
          ) : (
            <button {...props} data-scope="reaction" data-part="add" aria-label={text.addReaction}>
              <SmilePlus aria-hidden="true" size={15} />
            </button>
          ),
      }}
      renderContent={({ close }) => (
        <div
          role="group"
          aria-label={text.reactionPickerLabel}
          data-scope="reaction-picker"
          data-part="grid"
        >
          {SCOPED_REACTION_PICKER.map((emoji, index) => (
            <button
              key={emoji}
              ref={(element) => {
                buttons.current[index] = element;
              }}
              type="button"
              data-scope="reaction-picker"
              data-part="emoji"
              data-autofocus={index === 0 ? "" : undefined}
              tabIndex={index === 0 ? 0 : -1}
              aria-label={text.reactWith(emoji)}
              onKeyDown={(event) => move(event, index)}
              onClick={() => {
                close({ focus: "trigger" });
                onPick(emoji);
              }}
            >
              <span aria-hidden="true">{emoji}</span>
            </button>
          ))}
        </div>
      )}
    />
  );
}
