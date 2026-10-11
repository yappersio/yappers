// Turkish catalog mirror of ../en/diagnostics.ts (see that file's own doc).

import type { RelayConnection } from "../../../features/settings/diagnosticsModel";
import type { MessageCatalog } from "../../types";

export const diagnosticsMessages: MessageCatalog["diagnostics"] = {
  title: "Tanılama",
  description:
    "Bir hata bildirimi için gerekenler: bu sürüm, aktarma sunucuların ve bağlantı yolların, eşitlemenin durumu. Kimlikler sekiz karaktere kısaltılır; anahtar ya da mesaj metni eklenmez.",
  loading: "Tanılama okunuyor...",
  refresh: "Tanılamayı yenile",
  reportLabel: "Rapor",
  reportHint: "Aşağıdakilerin hepsi düz metin olarak, hata bildirimine yapıştırmak için.",
  copy: "Tanılamayı kopyala",
  copied: "Tanılama kopyalandı",
  copyFailed: "Tanılama kopyalanamadı.",
  logsLabel: "Günlükler",
  logsHint:
    "Son günlükler, en üstte bu raporla birlikte, seçtiğin bir dosyada. Anahtarlar, belirteçler, parolalar ve bağlantılar çıkarılır; mesaj metni ve kurtarma kelimeleri hiçbir zaman günlüğe yazılmaz.",
  saveLogs: "Günlükleri kaydet",
  logsSaved: (destination: string) => `Günlükler ${destination} konumuna kaydedildi`,
  saveLogsFailed: (code: string): string => {
    switch (code) {
      case "save_file_busy":
        return "Bir kaydetme penceresi zaten açık. Önce onu bitir, sonra yeniden dene.";
      case "save_file_write_failed":
        return "Dosya yazılamadı. Kaydedebileceğin bir yer seç, örneğin Belgeler klasörü.";
      case "save_file_unavailable":
        return "Burada dosya kaydetme kullanılamıyor.";
      case "save_logs_diagnostics_too_large":
        return "Rapor kaydedilemeyecek kadar büyük.";
      default:
        return "Günlükler kaydedilemedi. Yeniden dene.";
    }
  },
  unavailableLabel: "Okunamadı",
  buildTitle: "Bu derleme",
  version: "Sürüm",
  build: "Derleme",
  buildValue: (commit: string, profile: string, dirty: boolean) =>
    `${commit} · ${profile}${dirty ? " · yerel değişiklikler" : ""}`,
  frontend: "Arayüz",
  networkTitle: "Ağ",
  relays: "Aktarma sunucuları",
  relaysDefault: "Varsayılan sunucular",
  relaysCustom: "Kendi sunucuların",
  homeRelay: "Ana sunucu",
  homeRelayNone: "Bildirilmedi",
  relayConnection: "Sunucu bağlantısı",
  connection: (state: RelayConnection): string => {
    switch (state) {
      case "connected":
        return "Bağlı";
      case "connecting":
        return "Bağlanıyor";
      case "fell_back":
        return "Sunucun yanıt vermiyor, bu yüzden varsayılan sunucular kullanılıyor";
      case "off":
        return "Ağ çalışmadığı için kapalı";
      case "not_reported":
        return "Bildirilmedi";
    }
  },
  livePaths: "Canlı yollar",
  paths: (direct: number, relayed: number, unknown: number) =>
    `${direct} doğrudan, ${relayed} aktarma üzerinden` +
    `${unknown > 0 ? `, ${unknown} bilinmeyen` : ""}`,
  pathsNote: (spaces: number, unread: number) =>
    `Space ve kişi başına sayılır, ${spaces} Space üzerinden` +
    `${unread > 0 ? `; ${unread} tanesi okunamadı` : ""}.`,
  unresolvedRoutes: "Adresi olmayan yollar",
  networkProblem: "Ağ sorunu",
  syncTitle: "Eşitleme",
  syncNever: "Henüz çalışmadı",
  syncLast: "Son hesap eşitlemesi",
  syncTrigger: (trigger: string): string => {
    switch (trigger) {
      case "startup":
        return "Açılışta";
      case "account_mutation":
        return "Hesap değişince";
      case "interval":
        return "Zamanlanmış";
      case "route_upsert":
        return "Yol değişince";
      case "recovery_coalesced":
        return "Toparlanınca";
      case "sibling_ahead":
        return "Başka bir cihazda yenilik olunca";
      default:
        return trigger;
    }
  },
  syncRoutes: "Ulaşılan cihazlar",
  syncRoutesValue: (considered: number, succeeded: number, deferred: number, failed: number) =>
    `${considered} cihazdan ${succeeded} tanesi başarılı, ${deferred} ertelendi,` +
    ` ${failed} başarısız`,
  syncDocuments: "İşlenen belgeler",
  syncFailures: "Hatalar",
  syncFailuresNone: "Yok",
  syncLastFailure: "Son cihaz eşitleme hatası",
  syncSkippedContacts: "Atlanan kişiler",
  syncLastGovernanceFailure: "Son eş yönetim hatası",
  healthTitle: "Durum",
  healthData: "Yerel veriler",
  healthDataValue: (damaged: number, repaired: number, checking: boolean): string => {
    const running = checking ? "; denetimler sürüyor" : "";
    if (damaged === 0 && repaired === 0) return `Sorun bulunmadı${running}`;
    return `${damaged} hasarlı, ${repaired} onarıldı${running}`;
  },
  healthStorage: "Depolama",
  healthStorageFull: "Dolu",
  healthStorageOk: "Sınırın içinde",
  healthStopped: "Duran hizmetler",
  healthStoppedNone: "Yok",
  healthNoticeDamagedTitle: "Bazı yerel veriler hasarlı",
  healthNoticeDamaged:
    "Yappers'ın bazı bölümleri çalışmayabilir. Hesabını kurtarma kelimeleriyle geri yüklemek bunu düzeltir.",
  healthNoticeFullTitle: "Depolama dolu",
  healthNoticeFull: "Yeni dosyalar saklanabilsin diye biraz yer aç.",
  healthNoticeStoppedTitle: "Bir arka plan hizmeti durdu",
  healthNoticeStopped: "Yappers yeniden başlayana kadar mesajlar gecikebilir.",
};
