import type { ReactNode } from "react";

import type { HubMenuEntry } from "../../shared/ui/primitive/menuModel";

/** The row that copies the text selected inside a message, before its own actions. */
export const COPY_SELECTION_ITEM_ID = "copy-selection";

/**
 * The selected text belonging to this message row: the whole selection when it
 * starts or ends in the row, or when the pointer is on a node the selection
 * covers (a selection may run across several messages). Whitespace is kept
 * exactly as selected; a collapsed or empty selection is no selection.
 */
export function selectedMessageText(
  row: Element | null,
  target: EventTarget | null,
  selection: Selection | null,
): string | null {
  if (row === null || selection === null || selection.isCollapsed || selection.rangeCount === 0) {
    return null;
  }
  const text = selection.toString();
  if (text.length === 0) return null;
  const range = selection.getRangeAt(0);
  if (row.contains(range.commonAncestorContainer)) return text;
  if (target instanceof Node && row.contains(target)) {
    try {
      if (selection.containsNode(target, true)) return text;
    } catch {
      // A detached range cannot name what it covers; the menu stays the message's own.
    }
  }
  return null;
}

/**
 * The message's own menu, with Copy for the selected text first. Without a
 * selection it is exactly that menu; selecting text never removes an action.
 */
export function withSelectedTextCopy(
  items: readonly HubMenuEntry[],
  selectedText: string | null,
  label: string,
  copy: (text: string) => void,
  icon?: ReactNode,
): HubMenuEntry[] {
  if (selectedText === null || selectedText.length === 0) return [...items];
  return [
    {
      id: COPY_SELECTION_ITEM_ID,
      label,
      icon,
      onSelect: () => copy(selectedText),
    },
    ...items,
  ];
}
