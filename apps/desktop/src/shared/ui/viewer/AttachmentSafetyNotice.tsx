import { useI18n } from "../../../i18n/I18nProvider";
import { dangerousAttachmentName, type AttachmentSafety } from "../../files/attachmentSafety";
import { HubBadge } from "../primitive/HubBadge";

export function AttachmentSafetyNotice({ fileName, safety, compact = false }: { fileName: string; safety: AttachmentSafety | null; compact?: boolean }) {
  const { messages } = useI18n();
  const text = messages.viewer.safety;
  const dangerous = dangerousAttachmentName(fileName) || safety?.dangerous === true;
  if (!dangerous && safety?.mismatch !== true) return null;
  if (compact) return <span data-scope="attachment-safety" data-part="compact">
    {dangerous && <span aria-label={text.dangerous}><HubBadge kind="label" tone="danger" value={text.dangerous} /></span>}
    {safety?.mismatch === true && <span data-part="mismatch" data-tone="warning">{text.mismatchLabel}</span>}
  </span>;
  return <div data-scope="attachment-safety" data-part="root">
    {dangerous && <span role="status" aria-label={text.dangerous}><HubBadge kind="label" tone="danger" value={text.dangerous} /></span>}
    {safety?.mismatch === true && <p data-part="mismatch" data-tone="warning" role="status">{text.mismatch}</p>}
  </div>;
}
