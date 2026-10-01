import { splitFileName } from "../composite/HubAttachmentCard";
import { visibleAttachmentName } from "../../files/attachmentSafety";

/**
 * A file name that shortens in the middle: the start gives way with an
 * ellipsis when the box is narrow, the extension and the few characters
 * before it never do. The name is another member's claimed data, shown as
 * plain text in its own direction without bidi controls
 * (`splitFileName`, as the attachment card does).
 */
export function FileNameText({ name, full = false }: { name: string; full?: boolean }) {
  if (full) return <span data-scope="file-name" data-part="full" dir="ltr" data-selectable="">{visibleAttachmentName(name)}</span>;
  const { start, end } = splitFileName(name);
  return (
    <span data-scope="file-name" data-part="root" dir="auto" data-selectable="">
      <span data-scope="file-name" data-part="start">
        {start}
      </span>
      {end.length > 0 && (
        <span data-scope="file-name" data-part="end">
          {end}
        </span>
      )}
    </span>
  );
}
