import { anatomyProps } from "../../shared/ui/anatomy";
import { SmilePlus } from "lucide-react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubPopover } from "../../shared/ui/primitive/HubPopover";

import { EmojiPickerBody } from "../composer/EmojiPicker";

/** Where a picker's trigger sits: the message toolbar, or the end of the reaction bar. */
export type ScopedReactionPickerPlace = "toolbar" | "bar";

/**
 * The reaction picker (design-system 6.25, the picker reactions own): a
 * popover of the full shared emoji picker. Arrow keys,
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
  return (
    <HubPopover
      label={text.reactionPickerLabel}
      size="lg"
      onOpenChange={onOpenChange}
      trigger={{
        render: (props) =>
          place === "toolbar" ? (
            <button
              {...anatomyProps("button", {
...(props),
"tabIndex": tabIndex,
"className": "hub-icon-button hub-icon-button-sm",
"data-scope": "icon-button",
"data-part": "root",
"data-size": "sm",
"data-tone": "neutral",
"data-action": "react",
"aria-label": text.addReaction
})}
            >
              <span data-scope="icon-button" data-part="icon" aria-hidden="true" className="hub-has-scope hub-scope-icon-button hub-has-part hub-part-icon">
                <SmilePlus />
              </span>
            </button>
          ) : (
            <button {...anatomyProps("button", {
...(props),
"data-scope": "reaction",
"data-part": "add",
"aria-label": text.addReaction
})}>
              <SmilePlus aria-hidden="true" size={15} />
            </button>
          ),
      }}
      renderContent={({ close }) => (
        <EmojiPickerBody onPick={(emoji) => { close({ focus: "trigger" }); onPick(emoji); }} />
      )}
    />
  );
}
