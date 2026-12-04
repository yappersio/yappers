// "Save to My Yapps" where a Yapp message's other actions live: its message menu and App info.
// A Yapp My Yapps already holds shows "In My Yapps", disabled.

import { BookmarkCheck, BookmarkPlus } from "lucide-react";

import type { WebxdcAnyInstance } from "../../bridge/webxdcBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { commandErrorMessage } from "../../i18n/commandErrors";
import { useI18n } from "../../i18n/I18nProvider";
import type { HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { toast } from "../../shared/ui/overlay/toast";
import { saveToMyYapps, saveYappState, useSavedYappIds, type SaveYappState } from "./saveToMyYapps";
import { webxdcDisplayName } from "./WebxdcCard";

type Saveable = Pick<WebxdcAnyInstance, "instance" | "bundleHash" | "manifestName" | "bundleFileName">;

function useSave(instance: Saveable | null | undefined): { state: SaveYappState; save(): Promise<void> } {
  const ids = useSavedYappIds();
  const { messages, locale } = useI18n();
  const state = instance == null ? "unknown" : saveYappState(ids, instance.bundleHash);
  async function save() {
    if (instance == null) return;
    try {
      await saveToMyYapps(instance);
      toast.show({ tone: "positive", title: messages.webxdc.linkAdded(webxdcDisplayName(instance)) });
    } catch (error) {
      toast.show({ tone: "danger", title: commandErrorMessage(locale, commandErrorCode(error)) });
    }
  }
  return { state, save };
}

/** The message menu's entry for a Yapp message, or null for any other message. */
export function useSaveYappMenuEntry(instance: Saveable | null | undefined): HubMenuEntry | null {
  const { messages } = useI18n();
  const { state, save } = useSave(instance);
  if (instance == null) return null;
  return state === "saved"
    ? { id: "save-yapp", label: messages.webxdc.inMyYapps, icon: <BookmarkCheck aria-hidden="true" />, disabled: true, onSelect: () => undefined }
    : { id: "save-yapp", label: messages.webxdc.saveToMyYapps, icon: <BookmarkPlus aria-hidden="true" />,
      disabled: state === "unknown", onSelect: () => save() };
}

/** App info's button. */
export function SaveYappButton({ instance }: { instance: Saveable }) {
  const { messages } = useI18n();
  const { state, save } = useSave(instance);
  return state === "saved" ? (
    <HubButton variant="secondary" icon={<BookmarkCheck aria-hidden="true" />} disabled>
      {messages.webxdc.inMyYapps}
    </HubButton>
  ) : (
    <HubButton variant="secondary" icon={<BookmarkPlus aria-hidden="true" />} disabled={state === "unknown"}
      onClick={() => void save()}
    >
      {messages.webxdc.saveToMyYapps}
    </HubButton>
  );
}
