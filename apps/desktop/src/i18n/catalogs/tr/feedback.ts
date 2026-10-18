import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";

export function platformVaultErrorMessage(code: string): string | null {
  return code === "platform_vault_unavailable" || code === "platform_vault_access_failed"
    ? commandErrorMessage("tr", code, "feedback.platformVaultErrorMessage") : null;
}

export const feedbackMessages: MessageCatalog["feedback"] = {
  close: "Bildirimi kapat",
  iosBackupProtectionFailedTitle: "Yedekten koruma açılamadı",
  iosBackupProtectionFailedDetail:
    "Yappers çalışır ama verileri iCloud ya da cihaz yedeğine girebilir. Hesabını kurtarma kelimelerinle geri yükle. Yappers bir sonraki açılışta tekrar dener.",
  diagnosticCode: (code: string) => `Hata kodu: ${code}`,
  profileRefreshPending:
    "Profil kaydedildi. Ekran henüz yenilenmedi.",
  deviceRefreshDegraded:
    "Cihaz kaldırıldı. Ekran henüz yenilenmedi.",
  deviceRevokeCommittedDegraded:
    "Cihaz kaldırıldı; bazı ekranlar ya da ağ henüz güncellenmedi.",
  openIntentRejected:
    "Bu bağlantı açılamıyor: geçersiz ya da bu hesapta izin verilmiyor.",
};
