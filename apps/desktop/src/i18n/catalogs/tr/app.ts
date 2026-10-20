import type { MessageCatalog } from "../../types";

export const appMessages: MessageCatalog["app"] = {
  startupFailureTitle: "Yappers açılamadı",
  refreshStatus: "Durumu yenile",
  backupOpening: "Yedek açılıyor",
  appOpening: "Yappers açılıyor",
  optimizingStorage: "Bu cihazda depolama alanı düzenleniyor…",
  localDataUnavailable: "Yerel veri okunamadı.",
  schemaResetRequired:
    "Bu veriler başka bir Yappers sürümüne ait. Sıfırdan başlarsan eski veriler yeni adlı bir klasörde saklanır.",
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
    "Ağ etkinliği bu cihazın paket kayıtlarını gösterir. Ağın çalışması, karşı tarafın çevrimiçi olduğu ya da mesajın teslim edildiği anlamına gelmez.",
};
