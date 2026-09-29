// Whether the reader can see the window (plan slice T5): visible -- not minimised or hidden to the
// tray, where the document reports itself hidden -- and focused. A notification for the
// conversation on screen is redundant only while both hold.

export function documentAttended(
  doc: Pick<Document, "visibilityState" | "hasFocus"> = document,
): boolean {
  return doc.visibilityState === "visible" && doc.hasFocus();
}
