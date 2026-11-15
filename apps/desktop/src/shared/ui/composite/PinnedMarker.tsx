import { Pin } from "lucide-react";

/** The pinned marker one message row shows, shared by Space and DM timelines (#142). */
export function PinnedMarker({ label }: { label: string }) {
  return (
    <span data-scope="message-row" data-part="marker" data-type="caption"
      className="hub-has-scope hub-scope-message-row hub-has-part hub-part-marker"
    >
      <Pin aria-hidden="true" size={12} data-scope="message-row"
        data-part="marker-icon"
        className="hub-has-scope hub-scope-message-row hub-has-part hub-part-marker-icon"
      />
      {label}
    </span>
  );
}
