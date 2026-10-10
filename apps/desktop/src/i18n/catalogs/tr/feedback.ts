import type { MessageCatalog } from "../../types";

export function platformVaultErrorMessage(code: string): string | null {
  switch (code) {
    case "platform_vault_unavailable":
      return "İşletim sistemi anahtar kasası kullanılamıyor. İşletim sistemi oturumunuzun veya kimlik bilgisi deposunun kilidini açıp tekrar deneyin.";
    case "platform_vault_access_failed":
      return "İşletim sistemi anahtar kasasına erişilemedi. İşletim sistemi oturumunuzun veya kimlik bilgisi deposunun kilidini açıp tekrar deneyin.";
    default:
      return null;
  }
}

export const feedbackMessages: MessageCatalog["feedback"] = {
  close: "Bildirimi kapat",
  startupStoreConflictTitle: "Yappers verisi iki konumda bulundu.",
  startupStoreConflictDetail: (chosen: string, legacy: string) =>
    `${chosen} kullanılıyor. ${legacy} değiştirilmedi.`,
  iosBackupProtectionFailedTitle: "Cihaz yedek koruması başarısız",
  iosBackupProtectionFailedDetail:
    "Yappers çalışmaya devam edebilir, ancak uygulama verileri iCloud veya cihaz yedeklerine dahil edilebilir. Hesabını kurtarma kelimelerinle geri yükle. Yappers sonraki açılışta korumayı yeniden deneyecek.",
  diagnosticCode: (code: string) => `Tanı kodu: ${code}`,
  profileRefreshPending:
    "Profil kaydedildi. Yerel görünüm henüz yenilenmedi.",
  deviceRefreshDegraded:
    "Cihaz yetkisi iptal edildi. Kalıcı değişiklik tamamlandı, ancak yerel görünüm yenilenmedi.",
  deviceRevokeCommittedDegraded:
    "Cihaz yetkisi iptal edildi, ancak bazı yerel görünüm veya ağ yenileme işlemleri ilgi bekliyor.",
  openIntentRejected:
    "Bu açma isteği geçersiz, kullanılamıyor veya mevcut hesap durumunda izin verilmiyor.",
};
