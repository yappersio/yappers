import { commandErrorMessage } from "../../commandErrors";
export function platformVaultErrorMessage(code: string): string | null {
  return code === "platform_vault_unavailable" || code === "platform_vault_access_failed"
    ? commandErrorMessage("pt-BR", code, "feedback.platformVaultErrorMessage") : null;
}

export const feedbackMessages = {
  close: "Dispensar notificação",
  iosBackupProtectionFailedTitle: "Falha na proteção do backup",
  iosBackupProtectionFailedDetail:
    "Os dados do app podem acabar em backups do iCloud. O Yappers tenta de novo na próxima inicialização.",
  diagnosticCode: (code: string) => `Código de diagnóstico: ${code}`,
  profileRefreshPending:
    "Perfil salvo. A tela ainda não foi atualizada.",
  deviceRefreshDegraded:
    "Dispositivo revogado. A tela ainda não foi atualizada.",
  deviceRevokeCommittedDegraded:
    "Dispositivo revogado, mas algumas telas ou a rede ainda não foram atualizadas.",
  openIntentRejected:
    "Este link é inválido ou não é permitido aqui.",
} as const;
