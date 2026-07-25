import type { ConversationMessageSnapshot } from "../../bridge/backend";

export type MessageGroupPosition = "single" | "start" | "middle" | "end";

const GROUP_WINDOW_MS = 5 * 60 * 1_000;
const EMOJI_ONLY =
  /^(?:\p{Extended_Pictographic}|\p{Emoji_Presentation}|\p{Emoji_Modifier}|\p{Regional_Indicator}|\u200d|\ufe0f)+$/u;

export function messageGroupPosition(
  messages: readonly ConversationMessageSnapshot[],
  index: number,
): MessageGroupPosition {
  const current = messages[index];
  if (current === undefined) return "single";
  const joinsPrevious = sameGroup(messages[index - 1], current);
  const joinsNext = sameGroup(current, messages[index + 1]);
  if (joinsPrevious && joinsNext) return "middle";
  if (joinsPrevious) return "end";
  if (joinsNext) return "start";
  return "single";
}

export function isEmojiOnlyMessage(text: string): boolean {
  const compact = text.replace(/\s+/gu, "");
  return compact.length > 0 && EMOJI_ONLY.test(compact);
}

function sameGroup(
  first: ConversationMessageSnapshot | undefined,
  second: ConversationMessageSnapshot | undefined,
): boolean {
  return (
    first !== undefined &&
    second !== undefined &&
    first.direction === second.direction &&
    Math.abs(second.createdAtMs - first.createdAtMs) <= GROUP_WINDOW_MS
  );
}
