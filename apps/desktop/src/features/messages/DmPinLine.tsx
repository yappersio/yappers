import { Pin } from "lucide-react";

/**
 * #142: the small timeline line "X pinned a message". It takes the call line's system-line
 * styling: centered, secondary text, no author or actions.
 */
export function DmPinLine({
  label,
  atMs,
  timeLabel,
}: {
  label: string;
  atMs: number;
  timeLabel: string;
}) {
  return (
    <div
      data-scope="dm-pin-line"
      data-part="root"
      className="hub-has-scope hub-scope-dm-call-line hub-has-part hub-part-root"
    >
      <span
        data-scope="dm-pin-line"
        data-part="icon"
        aria-hidden="true"
        className="hub-has-scope hub-scope-dm-call-line hub-has-part hub-part-icon"
      >
        <Pin size={16} />
      </span>
      <span
        data-scope="dm-pin-line"
        data-part="text"
        data-type="caption"
        className="hub-has-scope hub-scope-dm-call-line hub-has-part hub-part-text"
      >
        {label}
      </span>
      <time
        data-scope="dm-pin-line"
        data-part="time"
        data-type="meta"
        dateTime={new Date(atMs).toISOString()}
        className="hub-has-scope hub-scope-dm-call-line hub-has-part hub-part-time"
      >
        {timeLabel}
      </time>
    </div>
  );
}
