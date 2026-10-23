import type { MessageCatalog } from "../../types";

export const appMessages: MessageCatalog["app"] = {
  startupFailureTitle: "Yappers açılamadı",
  refreshStatus: "Durumu yenile",
  backupOpening: "Yedek açılıyor",
  appOpening: "Yappers açılıyor",
  optimizingStorage: "Bu cihazda depolama alanı düzenleniyor…",
  localDataUnavailable: "Yerel veri okunamadı.",
  schemaResetRequired:
    "Veriler başka bir sürüme ait. Sıfırdan başlarsan eskisi ayrı bir klasörde kalır.",
  backendUnavailable: "Yappers'ın hizmeti yanıt vermiyor.",
  diagnosticCode: (code: string) => `Hata kodu: ${code}`,
  contentStorageDegraded: "Dosya deposunda sorun var.",
  pairing: "Eşleştiriliyor",
  networkServiceRunning: "Ağ çalışıyor",
  networkServiceStarting: "Ağ başlatılıyor",
  networkWaitingForAccount: "Ağ hesap bekliyor",
  networkNotConfigured: "Ağ kurulmadı",
  networkServiceError: "Ağ hatası",
  networkServiceStopped: "Ağ durdu",
  peerPresenceNotInferred: "Kimin çevrimiçi olduğu buradan anlaşılmaz",
  durableOutboxPreserved: "Gönderilecekler bu cihazda saklanıyor",
  utilityHelp: "Yardım",
  closeUtilityHelp: "Yardımı kapat",
  activityInspectorHelp:
    "Bu cihazın ağ kayıtlarını gösterir. Teslimi ya da çevrimiçi olmayı kanıtlamaz.",
};
