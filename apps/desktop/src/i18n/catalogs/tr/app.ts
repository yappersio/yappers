import type { MessageCatalog } from "../../types";

export const appMessages: MessageCatalog["app"] = {
  refreshStatus: "Durumu yenile",
  backupOpening: "Yedek açılıyor",
  appOpening: "Yappers açılıyor",
  localDataUnavailable: "Yerel veri okunamadı.",
  schemaResetRequired:
    "Bu sürüm yerel veri biçimini açamıyor. Hesabın ve dosyaların korundu. Yappers'dan çıkıp uyumlu bir sürüm kullan veya geliştirme verilerini kasıtlı olarak sıfırlamadan önce verilerini yedekle.",
  backendUnavailable: "Arka uç yanıt vermiyor.",
  diagnosticCode: (code: string) => `Tanı kodu: ${code}`,
  contentStorageDegraded: "İçerik deposu bakım gerektiriyor.",
  pairing: "Eşleştiriliyor",
  networkServiceRunning: "Ağ hizmeti çalışıyor",
  networkServiceStarting: "Ağ hizmeti başlatılıyor",
  networkWaitingForAccount: "Ağ bir hesap bekliyor",
  networkNotConfigured: "Ağ yapılandırılmamış",
  networkServiceError: "Ağ hizmeti hatası",
  networkServiceStopped: "Ağ hizmeti durduruldu",
  peerPresenceNotInferred: "Eş varlığı çıkarsanmıyor",
  durableOutboxPreserved: "Kalıcı giden kutusu yerel olarak korunuyor",
  utilityHelp: "Araç yardımı",
  closeUtilityHelp: "Araç yardımını kapat",
  activityInspectorHelp:
    "Ağ Etkinliği, yerel paket ve sağlayıcı kayıtlarını gösterir. Ağın çalışıyor olması bir eşin çevrimiçi olduğunu veya iletimin tamamlandığını kanıtlamaz.",
};
