// The setup steps answered before an account exists (the look, the connection, a phone's chat
// mode and its permissions), kept across a restart. iOS and Android end the app when a
// permission changes in Settings, where the permissions step sends people; without this the
// restart opened setup on its first step again (decision, 2026-10-26). A record older than
// RESUME_WINDOW_MS is a new start, which opens on the picker again.

import type { ChatMode } from "../../groups/chatModel";
import { accountStorage } from "../../../shared/storage/scopedStorage";

const KEY = "yappers.onboarding.progress.v1";
/** How long after its last answered step a restarted setup resumes where it was. */
export const RESUME_WINDOW_MS = 30 * 60_000;

export interface OnboardingProgress {
  experience: boolean;
  privacy: boolean;
  /** The phone's chat mode once picked; `null` before (and on desktop). */
  mode: ChatMode | null;
  permissions: boolean;
}

export const NO_ONBOARDING_PROGRESS: OnboardingProgress = { experience: false, privacy: false, mode: null, permissions: false };

export function readOnboardingProgress(nowMs = Date.now()): OnboardingProgress {
  try {
    const raw = accountStorage.getItem(KEY);
    if (!raw || raw.length > 512) return NO_ONBOARDING_PROGRESS;
    const value = JSON.parse(raw) as Record<string, unknown>;
    const { experience, privacy, mode, permissions, savedAtMs } = value ?? {};
    if (typeof experience !== "boolean" || typeof privacy !== "boolean" || typeof permissions !== "boolean"
      || (mode !== null && mode !== "spaces" && mode !== "lite")
      || typeof savedAtMs !== "number" || savedAtMs > nowMs || nowMs - savedAtMs > RESUME_WINDOW_MS) {
      return NO_ONBOARDING_PROGRESS;
    }
    return { experience, privacy, mode, permissions };
  } catch {
    return NO_ONBOARDING_PROGRESS;
  }
}

export function saveOnboardingProgress(progress: OnboardingProgress, nowMs = Date.now()): void {
  try { accountStorage.setItem(KEY, JSON.stringify({ ...progress, savedAtMs: nowMs })); }
  catch { /* Without storage a restart opens setup on its first step. */ }
}

export function clearOnboardingProgress(): void {
  try { accountStorage.removeItem(KEY); } catch { /* Nothing was kept. */ }
}
