// The taskbar overlay icon's picture (plan slice T5): a round badge in the look's danger colour
// (`--hub-danger-fill`, its text `--hub-danger-fill-fg`, so the icon matches the badges the app
// itself draws) with the count on it, painted on a canvas and handed to the window as raw RGBA
// (`Image.new`; decoding PNG would need a crate feature the desktop does not enable). An icon is
// kept per label and colour, so a count drawn once is reused and a look switch draws its own.

import { Image } from "@tauri-apps/api/image";

import { badgeLabel } from "./taskbarBadge";

/** The overlay is 16 logical pixels on the taskbar; 32 keeps it sharp on a scaled display. */
const ICON_SIZE = 32;
const FALLBACK_FILL = "#d63b41";
const FALLBACK_TEXT = "#ffffff";

const icons = new Map<string, Promise<Image | null>>();

function token(name: string): string {
  if (typeof document === "undefined") return "";
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

/** The badge as RGBA bytes, or `null` where there is no canvas. */
function paint(label: string, fill: string, text: string): Uint8Array | null {
  if (typeof document === "undefined") return null;
  const canvas = document.createElement("canvas");
  canvas.width = ICON_SIZE;
  canvas.height = ICON_SIZE;
  const context = canvas.getContext("2d");
  if (context === null) return null;
  // An assignment the canvas cannot parse is ignored, so each colour falls back to its default.
  context.fillStyle = FALLBACK_FILL;
  context.fillStyle = fill;
  context.beginPath();
  context.arc(ICON_SIZE / 2, ICON_SIZE / 2, ICON_SIZE / 2 - 1, 0, Math.PI * 2);
  context.fill();
  context.fillStyle = FALLBACK_TEXT;
  context.fillStyle = text;
  context.font = `bold ${label.length > 2 ? 15 : label.length > 1 ? 19 : 23}px sans-serif`;
  context.textAlign = "center";
  context.textBaseline = "middle";
  context.fillText(label, ICON_SIZE / 2, ICON_SIZE / 2 + 1);
  const { data } = context.getImageData(0, 0, ICON_SIZE, ICON_SIZE);
  return new Uint8Array(data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength));
}

/** The overlay icon for `count` (at least 1), or `null` when it cannot be drawn. */
export function badgeIcon(count: number): Promise<Image | null> {
  const label = badgeLabel(count);
  const fill = token("--hub-danger-fill");
  const text = token("--hub-danger-fill-fg");
  const key = `${label}|${fill}|${text}`;
  let icon = icons.get(key);
  if (icon === undefined) {
    icon = (async () => {
      try {
        const rgba = paint(label, fill, text);
        return rgba === null ? null : await Image.new(rgba, ICON_SIZE, ICON_SIZE);
      } catch {
        return null;
      }
    })();
    icons.set(key, icon);
    // A picture that could not be made is tried again next time.
    void icon.then((made) => {
      if (made === null) icons.delete(key);
    });
  }
  return icon;
}
