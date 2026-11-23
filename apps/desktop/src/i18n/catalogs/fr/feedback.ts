import { commandErrorMessage } from "../../commandErrors";
export function platformVaultErrorMessage(code: string): string | null {
  return code === "platform_vault_unavailable" || code === "platform_vault_access_failed"
    ? commandErrorMessage("fr", code, "feedback.platformVaultErrorMessage") : null;
}

export const feedbackMessages = {
  close: "Ignorer la notification",
  iosBackupProtectionFailedTitle: "Échec de la protection des sauvegardes",
  iosBackupProtectionFailedDetail:
    "Les données de l'appli peuvent se retrouver dans les sauvegardes iCloud. Yappers réessaiera au prochain démarrage.",
  diagnosticCode: (code: string) => `Code de diagnostic : ${code}`,
  profileRefreshPending:
    "Profil enregistré. L'écran ne s'est pas encore actualisé.",
  deviceRefreshDegraded:
    "Appareil révoqué. L'écran ne s'est pas encore actualisé.",
  deviceRevokeCommittedDegraded:
    "Appareil révoqué, mais certains écrans ou le réseau ne sont pas encore à jour.",
  openIntentRejected:
    "Ce lien est invalide ou n'est pas autorisé ici.",
} as const;
