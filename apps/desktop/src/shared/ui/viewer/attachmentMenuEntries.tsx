import { Copy, Download, ExternalLink, Forward, SmilePlus } from "lucide-react";
import { useEffect, useRef, type RefObject } from "react";

import { useI18n } from "../../../i18n/I18nProvider";
import type { HubMenuEntry } from "../primitive/menuModel";
import { registerAttachmentMenu, type AttachmentMenuAction } from "./attachmentMenu";

/** What each of a file's menu actions does; an action without a handler is left out. */
export type AttachmentMenuHandlers = Partial<Record<AttachmentMenuAction, () => void | Promise<void>>>;

const ICONS: Record<AttachmentMenuAction, typeof Copy> = {
  "copy-image": Copy,
  "save-as": Download,
  "open-system": ExternalLink,
  "save-sticker": SmilePlus,
  forward: Forward,
};

/** A file's menu entries for `actions`, labelled in the reader's language. */
export function useAttachmentMenuEntries(): (actions: readonly AttachmentMenuAction[], handlers: AttachmentMenuHandlers) => HubMenuEntry[] {
  const { messages } = useI18n();
  const labels: Record<AttachmentMenuAction, string> = {
    "copy-image": messages.forward.copyImage,
    "save-as": messages.forward.saveAs,
    "open-system": messages.viewer.openSystem,
    "save-sticker": messages.expressions.info.add,
    forward: messages.forward.forwardFile,
  };
  return (actions, handlers) => actions.flatMap((action) => {
    const handler = handlers[action];
    if (handler === undefined) return [];
    const Icon = ICONS[action];
    return [{ id: `file-${action}`, label: labels[action], icon: <Icon aria-hidden="true" />, onSelect: handler }];
  });
}

/**
 * Registers the menu of the file whose root is `ref`'s element, so the message row's menu opens
 * with it when the pointer is on the file. `build` is read when the menu opens.
 */
export function useAttachmentMenu(ref: RefObject<Element | null>, build: () => HubMenuEntry[]): void {
  const latest = useRef(build);
  latest.current = build;
  useEffect(() => {
    const element = ref.current;
    if (element === null) return undefined;
    registerAttachmentMenu(element, () => latest.current());
    return () => registerAttachmentMenu(element, null);
  });
}
