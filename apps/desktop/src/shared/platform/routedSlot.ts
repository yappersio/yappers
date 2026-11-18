// The slot a routed push notice was tapped for (#156). A cold tap can arrive before the page
// that handles it, so both mobile bridges keep it until this call takes it once.

import { requestAndroidNative } from "./androidNative";

const SLOT_PATTERN = /^[0-9a-f]{16}$/;

/** Whether `value` names a slot. */
export function isRoutedSlot(value: unknown): value is string {
  return typeof value === "string" && SLOT_PATTERN.test(value);
}

/** Takes the slot a routed notice tap kept for this page; both mobile bridges answer it. */
export async function takePendingRoutedSlot(): Promise<string | null> {
  try {
    const value = await requestAndroidNative<{ slot?: unknown }>("notifications.takeRoutedSlot");
    return isRoutedSlot(value?.slot) ? value.slot : null;
  } catch {
    return null;
  }
}
