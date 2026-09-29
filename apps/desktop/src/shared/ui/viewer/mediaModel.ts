// The audio and video players' pure rules: clock text, seeking and volume.

/** "3:07", or "1:02:03" from an hour up; a length that is not known yet (NaN, infinite) is "0:00". */
export function formatClock(seconds: number): string {
  const whole = Number.isFinite(seconds) && seconds > 0 ? Math.floor(seconds) : 0;
  const hours = Math.floor(whole / 3_600);
  const minutes = Math.floor((whole % 3_600) / 60);
  const rest = String(whole % 60).padStart(2, "0");
  return hours > 0 ? `${hours}:${String(minutes).padStart(2, "0")}:${rest}` : `${minutes}:${rest}`;
}

/** Whether the element reports a length the seek bar can use (a stream reports Infinity). */
export function hasDuration(duration: number): boolean {
  return Number.isFinite(duration) && duration > 0;
}

/** The time `delta` seconds from `current`, kept inside the media. */
export function seekTarget(current: number, delta: number, duration: number): number {
  const end = hasDuration(duration) ? duration : Math.max(0, current);
  return Math.min(end, Math.max(0, current + delta));
}

/** A volume level (0 to 1) moved by `delta`, kept in range and rounded to whole percent. */
export function stepVolume(volume: number, delta: number): number {
  return Math.round(Math.min(1, Math.max(0, volume + delta)) * 100) / 100;
}

export type VolumeGlyph = "muted" | "low" | "high";

/** Which speaker glyph the volume button wears. */
export function volumeGlyph(volume: number, muted: boolean): VolumeGlyph {
  if (muted || volume <= 0) return "muted";
  return volume < 0.5 ? "low" : "high";
}
