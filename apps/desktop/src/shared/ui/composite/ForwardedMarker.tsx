import { Forward } from "lucide-react";

/**
 * The "Forwarded" label a forwarded message wears above its body, in the pinned marker's line
 * (Space, group and DM timelines). It names no original author or chat: the label is all a
 * forward carries.
 */
export function ForwardedMarker({ label }: { label: string }) {
  return (
    <span data-scope="message-row" data-part="marker" data-marker="forwarded" data-type="caption"
      className="hub-has-scope hub-scope-message-row hub-has-part hub-part-marker"
    >
      <Forward aria-hidden="true" size={12} data-scope="message-row"
        data-part="marker-icon"
        className="hub-has-scope hub-scope-message-row hub-has-part hub-part-marker-icon"
      />
      {label}
    </span>
  );
}
