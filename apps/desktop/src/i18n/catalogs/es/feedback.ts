import { commandErrorMessage } from "../../commandErrors";
export function platformVaultErrorMessage(code: string): string | null {
  return code === "platform_vault_unavailable" || code === "platform_vault_access_failed"
    ? commandErrorMessage("en", code, "feedback.platformVaultErrorMessage") : null;
}

export const feedbackMessages = {
  close: "Descartar notificación",
  iosBackupProtectionFailedTitle: "Falló la protección de la copia de seguridad",
  iosBackupProtectionFailedDetail:
    "Los datos de la app pueden acabar en copias de iCloud. Yappers lo reintenta al próximo inicio.",
  diagnosticCode: (code: string) => `Código de diagnóstico: ${code}`,
  profileRefreshPending:
    "Perfil guardado. La pantalla aún no se ha actualizado.",
  deviceRefreshDegraded:
    "Dispositivo revocado. La pantalla aún no se ha actualizado.",
  deviceRevokeCommittedDegraded:
    "Dispositivo revocado, pero algunas pantallas o la red aún no se han actualizado.",
  openIntentRejected:
    "Este enlace no es válido o no está permitido aquí.",
} as const;
