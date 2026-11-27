import { isImeKey } from "../../shared/ui/composite/sendMorphModel";

/** One password submit: Enter, not auto-repeating, not an IME commit, and not while one is in flight. */
export function isChatLockSubmit(
  event: { key: string; repeat: boolean; isComposing: boolean; keyCode: number },
  busy: boolean,
): boolean {
  return event.key === "Enter" && !event.repeat && !busy && !isImeKey(event);
}
