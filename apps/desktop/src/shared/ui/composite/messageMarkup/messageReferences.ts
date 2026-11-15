// #220: a message's stable references, as the host returns them: spans in
// UTF-16 code units of the shown text, and what each names for this reader.

export type MessageReferenceKind =
  | "channel"
  | "unknownChannel"
  | "member"
  | "role"
  | "unknownRole";

export interface MessageTextReference {
  start: number;
  end: number;
  kind: MessageReferenceKind;
  id?: string;
  channelType?: "text" | "voice";
  named?: boolean;
}

/** The references wholly inside `text`, with spans relative to it. */
export function referencesIn(
  text: string,
  offset: number,
  references: readonly MessageTextReference[],
): MessageTextReference[] {
  return references
    .filter((reference) => reference.start >= offset && reference.end <= offset + text.length)
    .map((reference) => ({
      ...reference,
      start: reference.start - offset,
      end: reference.end - offset,
    }))
    .sort((left, right) => left.start - right.start);
}
