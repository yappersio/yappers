import type { ScopedMessage } from "../../bridge/scopedMessageDto";

/** The small markers after a message: "(edited)" and ADR 0066's "arrived after removal". */
export function messageMarkers(
  message: Pick<ScopedMessage, "edited" | "content" | "arrivedAfterRemoval">,
  text: { editedMarker: string; arrivedAfterRemoval: string },
): string | undefined {
  const markers = [
    message.edited && message.content.kind === "available" ? text.editedMarker : null,
    message.arrivedAfterRemoval === true ? text.arrivedAfterRemoval : null,
  ].filter((marker): marker is string => marker !== null);
  return markers.length === 0 ? undefined : markers.join(" · ");
}
