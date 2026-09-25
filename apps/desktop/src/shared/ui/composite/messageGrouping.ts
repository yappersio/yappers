// Message grouping (design-system 6.46, finding F-08): consecutive messages by
// the same author within five minutes of the group's first message form one
// group. A group never spans two calendar days (the date divider sits
// between them) and breaks where the caller asks (the "New messages"
// divider). A group's key is its first message's key, so appends never
// remount the group they join.

/** A group's span, measured from its first message. */
export const GROUP_WINDOW_MS = 5 * 60_000;

export interface MessageGroup<M> {
  /** The first message's key. */
  key: string;
  author: string;
  /** The first message's time, in epoch milliseconds. */
  startedAtMs: number;
  messages: M[];
}

export interface GroupingAccessors<M> {
  keyOf(message: M): string;
  authorOf(message: M): string;
  timeOf(message: M): number;
  /** The calendar day a time falls on, in the reader's time zone (for example "2026-09-25"). */
  dayOf(timeMs: number): string;
  /** Starts a new group before this message regardless of author and time. */
  breakBefore?(message: M): boolean;
}

/** Groups `messages`, which must be ordered oldest first. */
export function groupMessages<M>(
  messages: readonly M[],
  accessors: GroupingAccessors<M>,
): MessageGroup<M>[] {
  const groups: MessageGroup<M>[] = [];
  let current: MessageGroup<M> | null = null;
  for (const message of messages) {
    const author = accessors.authorOf(message);
    const time = accessors.timeOf(message);
    if (current !== null && continuesGroup(current, author, time, message, accessors)) {
      current.messages.push(message);
      continue;
    }
    current = { key: accessors.keyOf(message), author, startedAtMs: time, messages: [message] };
    groups.push(current);
  }
  return groups;
}

function continuesGroup<M>(
  group: MessageGroup<M>,
  author: string,
  time: number,
  message: M,
  accessors: GroupingAccessors<M>,
): boolean {
  if (group.author !== author) return false;
  if (accessors.breakBefore?.(message) === true) return false;
  const elapsed = time - group.startedAtMs;
  if (elapsed < 0 || elapsed > GROUP_WINDOW_MS) return false;
  return accessors.dayOf(time) === accessors.dayOf(group.startedAtMs);
}

/** A local calendar day key ("YYYY-MM-DD") in the runtime's time zone. */
export function localDayKey(timeMs: number): string {
  const date = new Date(timeMs);
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${date.getFullYear()}-${month}-${day}`;
}
