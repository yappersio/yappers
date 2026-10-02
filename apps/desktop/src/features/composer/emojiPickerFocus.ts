/** Return to the same choice when possible, or its currently displayed preferred-tone variant. */
export function emojiPickerReturnKey(items: readonly { key: string; baseChar?: string }[],
  preferred: string | undefined, baseChar: string | undefined): string | undefined {
  return items.find((item) => item.key === preferred)?.key ??
    items.find((item) => baseChar !== undefined && item.baseChar === baseChar)?.key ?? items[0]?.key;
}
