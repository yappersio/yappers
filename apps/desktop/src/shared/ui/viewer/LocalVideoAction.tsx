import { Eye, FolderOpen } from "lucide-react";
import { useI18n } from "../../../i18n/I18nProvider";
import { dangerousAttachmentName } from "../../files/attachmentSafety";
import { mobileAttachmentRuntime } from "../../platform/mobileAttachmentActions";
import { toast } from "../overlay/toast";
import { useConfirm } from "../overlay/useConfirm";
import { HubIconButton } from "../primitive/HubButton";
import { revealAttachmentSafely } from "./attachmentActions";
import type { ViewerSource } from "./previewContent";

/** A locally held attachment has a filesystem destination only after Save. */
export function LocalVideoAction({ source, savedTo, mismatch, onOpen }: {
  source: ViewerSource;
  savedTo: string | null;
  mismatch: boolean;
  onOpen(): void;
}) {
  const { messages } = useI18n();
  const confirm = useConfirm();
  if (savedTo === null || mobileAttachmentRuntime()) {
    return <HubIconButton size="md" label={messages.downloads.open} icon={<Eye aria-hidden="true" />} onClick={onOpen} />;
  }
  return <HubIconButton size="md" label={messages.downloads.showInFolder} icon={<FolderOpen aria-hidden="true" />}
    onClick={() => void revealAttachmentSafely({ source, destination: savedTo, confirm,
      text: messages.viewer.safety, dangerous: mismatch || dangerousAttachmentName(source.fileName),
      onFailure: (title) => toast.show({ tone: "danger", title }) })} />;
}
