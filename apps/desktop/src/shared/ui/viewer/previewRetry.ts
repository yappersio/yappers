/**
 * How a preview whose locally available file is not readable yet waits before trying again
 * (#201). A sender's write, or a private room's decryption, can finish after the row is drawn;
 * after the last wait a still-blank picture is a real failure.
 */
const PREVIEW_RETRY_MS = [300, 900, 2_000, 4_000] as const;

export function previewRetryDelay(attempt: number): number | null {
  return PREVIEW_RETRY_MS[attempt] ?? null;
}
