import { commandErrorMessage } from "../../commandErrors";
export function platformVaultErrorMessage(code: string): string | null {
  return code === "platform_vault_unavailable" || code === "platform_vault_access_failed"
    ? commandErrorMessage("de", code, "feedback.platformVaultErrorMessage") : null;
}

export const feedbackMessages = {
  close: "Benachrichtigung schließen",
  iosBackupProtectionFailedTitle: "Backup-Schutz fehlgeschlagen",
  iosBackupProtectionFailedDetail:
    "App-Daten könnten in iCloud-Backups landen. Yappers versucht es beim nächsten Start erneut.",
  diagnosticCode: (code: string) => `Diagnosecode: ${code}`,
  profileRefreshPending:
    "Profil gespeichert. Der Bildschirm wurde noch nicht aktualisiert.",
  deviceRefreshDegraded:
    "Gerät entfernt. Der Bildschirm wurde noch nicht aktualisiert.",
  deviceRevokeCommittedDegraded:
    "Gerät entfernt, aber einige Bildschirme oder das Netzwerk wurden noch nicht aktualisiert.",
  openIntentRejected:
    "Dieser Link ist ungültig oder hier nicht erlaubt.",
} as const;
