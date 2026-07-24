export interface MenuItemState {
  disabled?: boolean;
}

export function nextEnabledMenuIndex(
  items: readonly MenuItemState[],
  current: number,
  direction: 1 | -1,
) {
  if (items.length === 0) return -1;
  for (let offset = 1; offset <= items.length; offset += 1) {
    const index = (current + direction * offset + items.length) % items.length;
    if (!items[index]?.disabled) return index;
  }
  return -1;
}

export function edgeEnabledMenuIndex(
  items: readonly MenuItemState[],
  edge: "first" | "last",
) {
  const start = edge === "first" ? 0 : items.length - 1;
  const direction = edge === "first" ? 1 : -1;
  for (
    let index = start;
    index >= 0 && index < items.length;
    index += direction
  ) {
    if (!items[index]?.disabled) return index;
  }
  return -1;
}
