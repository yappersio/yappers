export interface Point { x: number; y: number }
export const BUBBLE = 52;
export const HOLD_MS = 600;

export function drawerSwipe(start: Point, x: number, y: number) {
  const dx = x - start.x;
  if (Math.abs(dx) < 48 || Math.abs(dx) < Math.abs(y - start.y) * 1.5) return null;
  return dx > 0 ? "close" : "open";
}

// Positions are relative to the safe rectangle. Fill the nearest free
// vertical position on the chosen edge, then use the opposite side.
export function snapBubble(point: Point, width: number, height: number, occupied: Point[]): Point {
  const right = Math.max(0, width - BUBBLE);
  const bottom = Math.max(0, height - BUBBLE);
  const y = Math.min(bottom, Math.max(0, point.y));
  const edge = point.x < right / 2 ? 0 : right;
  const gap = BUBBLE + 6;
  const choices = [y, 0, bottom, ...occupied.flatMap((other) => [other.y - gap, other.y + gap])]
    .filter((candidate) => candidate >= 0 && candidate <= bottom)
    .sort((a, b) => Math.abs(a - y) - Math.abs(b - y));
  for (const x of [edge, right - edge]) {
    for (const top of choices) {
      if (occupied.every((other) => Math.abs(other.x - x) >= gap || Math.abs(other.y - top) >= gap)) {
        return { x, y: top };
      }
    }
  }
  return { x: edge, y };
}

// A hold consumes the touch. Dragging cancels both tap and hold.
export function bubblePress(onHold: () => void) {
  let action: "tap" | "drag" | "hold" = "tap";
  const timer = setTimeout(() => { action = "hold"; onHold(); }, HOLD_MS);
  return {
    move(dx: number, dy: number) {
      if (action === "tap" && Math.hypot(dx, dy) >= 8) {
        clearTimeout(timer);
        action = "drag";
      }
      return action === "drag";
    },
    end(): "tap" | "drag" | "hold" {
      clearTimeout(timer);
      return action;
    },
  };
}
