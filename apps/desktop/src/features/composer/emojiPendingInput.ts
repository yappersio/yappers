export interface PendingEmojiTicket { value: string; caret: number; context: string; serial: number }
export interface EmojiInputSnapshot {
  value: string; start: number; end: number; context: string;
  focused: boolean; enabled: boolean; composing: boolean;
}

/** A lazy-load continuation owns only the exact input action that requested it. */
export function createPendingEmojiInput() {
  let serial = 0;
  return {
    cancel() { ++serial; },
    begin(value: string, caret: number, context: string): PendingEmojiTicket {
      return { value, caret, context, serial: ++serial };
    },
    consume(ticket: PendingEmojiTicket, now: EmojiInputSnapshot): boolean {
      if (ticket.serial !== serial) return false;
      ++serial;
      return now.enabled && now.focused && !now.composing && now.context === ticket.context &&
        now.value === ticket.value && now.start === ticket.caret && now.end === ticket.caret;
    },
  };
}
