import type {
  AccountBackupResponse,
  AppSnapshot,
} from "../../../bridge/backend";
import type { LoadState } from "../../../state/canonical/canonicalStore";
import { retainsAccountSecret } from "../../recovery/secretLifecycle";

export interface BackupSecretSession {
  accountId: string;
  origin: "create" | "resume";
  words: string;
  verificationPositions: [number, number, number];
}

export type BackupSessionResult =
  | { kind: "ready"; session: BackupSecretSession }
  | { kind: "invalid"; code: "backup_response_invalid" };

export function takeBackupSession(
  response: AccountBackupResponse,
  origin: BackupSecretSession["origin"],
): BackupSessionResult {
  const words = response.backupWords;
  response.backupWords = "";
  const account = response.snapshot.account;
  if (account.state !== "ready" || !account.backupPending) {
    return { kind: "invalid", code: "backup_response_invalid" };
  }

  const phrase = splitWords(words);
  const positions = response.verificationPositions;
  if (
    phrase.length === 0 ||
    !Array.isArray(positions) ||
    positions.length !== 3 ||
    new Set(positions).size !== 3 ||
    positions.some(
      (position) =>
        !Number.isSafeInteger(position) ||
        position < 0 ||
        position >= phrase.length,
    )
  ) {
    return { kind: "invalid", code: "backup_response_invalid" };
  }

  return {
    kind: "ready",
    session: {
      accountId: account.accountId,
      origin,
      words,
      verificationPositions: [
        positions[0],
        positions[1],
        positions[2],
      ],
    },
  };
}

export function retainsBackupSession(
  session: BackupSecretSession,
  state: LoadState,
): boolean {
  if (state.kind !== "ready" || state.snapshot.account.state !== "ready") {
    return false;
  }
  return (
    state.snapshot.account.backupPending &&
    retainsAccountSecret(
      session.accountId,
      state.snapshot.account.accountId,
    )
  );
}

export function canInstallBackupSession(
  session: BackupSecretSession,
  state: LoadState,
  requestToken: number,
  activeRequestToken: number,
  mounted: boolean,
): boolean {
  return (
    mounted &&
    requestToken === activeRequestToken &&
    retainsBackupSession(session, state)
  );
}

export function offersCreateSessionProfile(
  session: BackupSecretSession,
): boolean {
  return session.origin === "create";
}

export function backupCompletionSettled(snapshot: AppSnapshot): boolean {
  return (
    snapshot.account.state === "ready" &&
    !snapshot.account.backupPending
  );
}

export function clearBackupSession(session: BackupSecretSession | null): null {
  if (session !== null) {
    session.words = "";
  }
  return null;
}

function splitWords(words: string): string[] {
  const trimmed = words.trim();
  return trimmed.length === 0 ? [] : trimmed.split(/\s+/);
}
