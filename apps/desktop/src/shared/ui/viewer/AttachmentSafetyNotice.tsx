import { useI18n } from "../../../i18n/I18nProvider";
import { inspectedAttachmentDangerous, type AttachmentSafety } from "../../files/attachmentSafety";
import { HubBadge } from "../primitive/HubBadge";

export function AttachmentSafetyNotice({ fileName, safety, compact = false }: { fileName: string; safety: AttachmentSafety | null; compact?: boolean }) {
  const { messages } = useI18n();
  const text = messages.viewer.safety;
  const dangerous = inspectedAttachmentDangerous(fileName, safety);
  if (!dangerous && safety?.mismatch !== true) return null;
  if (compact) return <span data-scope="attachment-safety" data-part="compact"
    className="hub-has-scope hub-scope-attachment-safety hub-has-part hub-part-compact"
  >
    {dangerous && <span aria-label={text.dangerous}><HubBadge kind="label" tone="danger" value={text.dangerous} /></span>}
    {safety?.mismatch === true && <span data-part="mismatch" data-tone="warning"
      className="hub-has-part hub-part-mismatch"
    >{text.mismatchLabel}</span>}
    {safety?.archiveRisky === true && <span data-part="mismatch" data-tone="warning"
      className="hub-has-part hub-part-mismatch"
    >{text.archiveRisky}</span>}
  </span>;
  return <div data-scope="attachment-safety" data-part="root"
    className="hub-has-scope hub-scope-attachment-safety hub-has-part hub-part-root"
  >
    {dangerous && <span role="status" aria-label={text.dangerous}><HubBadge kind="label" tone="danger" value={text.dangerous} /></span>}
    {safety?.mismatch === true && <p data-part="mismatch" data-tone="warning" role="status"
      className="hub-has-part hub-part-mismatch"
    >{text.mismatch}</p>}
    {safety?.archiveRisky === true && <p data-part="mismatch" data-tone="warning" role="status"
      className="hub-has-part hub-part-mismatch"
    >{text.archiveRisky}</p>}
  </div>;
}
