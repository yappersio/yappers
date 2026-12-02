// One file's menu as its card and its viewer offer it: the actions `attachmentMenuActions`
// allows, each wired to the owner's own Save, open-with path and Forward, and Copy image read from
// the viewer's clean copy of the picture. Built when the menu opens.

import { useI18n } from "../../../i18n/I18nProvider";
import { attachmentHandoffMime, type ExpectedAttachmentMetadata } from "../../files/attachmentSafety";
import { toast } from "../overlay/toast";
import { useConfirm } from "../overlay/useConfirm";
import type { HubMenuEntry } from "../primitive/menuModel";
import { attachmentMenuActions, attachmentMenuKind, clipboardTakesImages, copyImageToClipboard } from "./attachmentMenu";
import { useAttachmentMenuEntries, type AttachmentMenuHandlers } from "./attachmentMenuEntries";
import { saveAttachmentSafely } from "./attachmentActions";
import type { ViewerSource } from "./previewContent";

export interface AttachmentFileMenuOptions {
  source: ViewerSource;
  /** The plaintext is on this device. */
  available: boolean;
  /** The owner offers Save for this file now. */
  canSave: boolean;
  /** Forward is offered (the file reads and nothing holds it back). */
  forwardable: boolean;
  /** The file is a sticker message's one file. */
  sticker?: boolean;
  save?(): void;
  /** The phone's hand-off to another app; absent where none exists. */
  openSystem?(expected: ExpectedAttachmentMetadata, mime: string): Promise<void>;
  forward?(): void;
  saveSticker?(): void | Promise<void>;
}

/** The builder of one file's menu entries. */
export function useAttachmentFileMenu(options: AttachmentFileMenuOptions): () => HubMenuEntry[] {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const entries = useAttachmentMenuEntries();
  const viewer = messages.viewer;
  return () => {
    const { source, openSystem } = options;
    const kind = attachmentMenuKind(source.fileName, source.mediaType, options.sticker === true);
    const actions = attachmentMenuActions(kind, {
      available: options.available,
      canSave: options.canSave && options.save !== undefined,
      canOpenSystem: openSystem !== undefined,
      canCopyImage: clipboardTakesImages(),
      canForward: options.forwardable && options.forward !== undefined,
      canSaveSticker: options.saveSticker !== undefined,
    });
    const handlers: AttachmentMenuHandlers = {
      "copy-image": async () => {
        try {
          await copyImageToClipboard(() => source.load());
          toast.show({ tone: "positive", title: messages.forward.imageCopied, dedupeKey: "attachment-image-copied" });
        } catch {
          toast.show({ tone: "danger", title: messages.forward.copyImageFailed });
        }
      },
      "save-as": options.save,
      "open-system": openSystem === undefined ? undefined : async () => {
        const result = await saveAttachmentSafely({ source, confirm, previewUnavailable: true, handoff: true,
          text: { ...viewer.safety, saveTitle: viewer.openSystemTitle, confirmSave: viewer.openSystem },
          save: async (expected, inspected) => {
            try {
              await openSystem(expected, attachmentHandoffMime(expected.mediaType, inspected));
              return { ok: true, destination: null };
            } catch {
              return { ok: false, message: viewer.openSystemFailed };
            }
          },
        });
        if (!result.ok) toast.show({ tone: "danger", title: result.message });
      },
      "save-sticker": options.saveSticker,
      forward: options.forward,
    };
    return entries(actions, handlers);
  };
}
