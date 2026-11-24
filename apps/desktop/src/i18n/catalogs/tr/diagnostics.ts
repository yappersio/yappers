import { commandErrorMessage } from "../../commandErrors";
// Turkish catalog mirror of ../en/diagnostics.ts (see that file's own doc).

import type { RelayConnection } from "../../../features/settings/diagnosticsModel";
import type { MessageCatalog } from "../../types";

export const diagnosticsMessages: MessageCatalog["diagnostics"] = {
  title: "Tanılama",
  description:
    "Hata bildirimi için. Anahtar ya da mesaj metni eklenmez.",
  loading: "Tanılama yükleniyor…",
  refresh: "Tanılamayı yenile",
  reportLabel: "Rapor",
  reportHint: "Hata bildirimine yapıştırmak için düz metin.",
  copy: "Tanılamayı kopyala",
  copied: "Tanılama kopyalandı",
  copyFailed: "Tanılama kopyalanamadı.",
  logsLabel: "Günlükler",
  logsHint:
    "Son günlükler seçtiğin dosyaya yazılır. Gizli bilgiler ve mesajlar eklenmez.",
  saveLogs: "Günlükleri kaydet",
  shareLogs: "Günlükleri paylaş",
  shareLogsHint:
    "Son günlükleri paylaşım menüsüyle gönder. Gizli bilgiler ve mesajlar eklenmez.",
  logsSaved: (destination: string) => `Günlükler ${destination} konumuna kaydedildi`,
  saveLogsFailed: (code: string): string => commandErrorMessage("tr", code, "diagnostics.saveLogsFailed"),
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
        return "Sunucun yanıt vermiyor; varsayılanlar kullanılıyor";
      case "off":
        return "Ağ çalışmadığı için kapalı";
      case "not_reported":
        return "Bildirilmedi";
    }
  },
  livePaths: "Canlı yollar",
  paths: (direct: number, relayed: number, unknown: number) =>
    `${direct} doğrudan, ${relayed} sunucu üzerinden` +
    `${unknown > 0 ? `, ${unknown} bilinmeyen` : ""}`,
  pathsNote: (spaces: number, unread: number) =>
    `Space ve kişi başına sayılır, toplam ${spaces} Space için` +
    `${unread > 0 ? `; ${unread} tanesi okunamadı` : ""}.`,
  unresolvedRoutes: "Adresi olmayan yollar",
  networkProblem: "Ağ sorunu",
  attachmentTransfersTitle: "Dosya aktarımları",
  attachmentTransferBytes: "Bayt",
  attachmentTransferTime: "Süre",
  attachmentTransferRanges: "Aralık",
  attachmentTransferHolders: "Kaynak",
  attachmentTransferTransport: "Taşıma",
  attachmentTransferRetries: "Tekrar",
  attachmentTransferStalls: "Takılma",
  attachmentTransferRtt: "En düşük RTT",
  attachmentTransferMs: (value: string) => `${value} ms`,
  attachmentTransferNone: "—",
  attachmentTransport: {
    direct: "Doğrudan",
    relay: "Aktarma",
    mixed: "Karışık",
    unknown: "Bilinmiyor",
  },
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
        return "Diğer değişiklik";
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
  syncLastGovernanceFailure: "Son Space ayarı eşitleme hatası",
  healthTitle: "Durum",
  healthData: "Yerel veriler",
  healthDataValue: (damaged: number, repaired: number, checking: boolean): string => {
    const running = checking ? "; kontrol sürüyor" : "";
    if (damaged === 0 && repaired === 0) return `Sorun bulunmadı${running}`;
    return `${damaged} hasarlı, ${repaired} onarıldı${running}`;
  },
  healthStorage: "Depolama",
  healthStorageFull: "Dolu",
  healthStorageOk: "Sınırın içinde",
  healthStopped: "Duran hizmetler",
  healthStoppedNone: "Yok",
  unavailableValue: "Yenilemeyi dene",
  networkFailed: "Bağlanılamadı",
  syncFailed: "Eşitlenemedi",
  serviceUnknown: "Arka plan hizmeti",
  services: {
    content_provider_lifecycle: "Dosya erişimi",
    protocol_server: "Bağlantılar",
    mailbox_poll: "Mesaj kontrolü",
    account_restore_service: "Hesap kurtarma",
    account_recovery_discovery: "Kurtarma araması",
    scoped_room_sessions: "Space bağlantıları",
    profile_publication: "Profil güncellemeleri",
    profile_photos: "Profil fotoğrafları",
    backup_buddies: "Güvenilir arkadaşlar",
    dm_history: "Mesaj geçmişi",
    cached_mirrors: "Kaydedilen Space'ler",
    attachment_retries: "Dosya indirmeleri",
    account_sync: "Cihaz eşitleme",
    route_publication: "Cihaz bulma",
    manifest_refresh: "Hesap güncellemeleri",
    delivery_retry: "Mesaj gönderimi",
    relationship_publication: "Arkadaş güncellemeleri",
    friend_resync: "Arkadaş eşitleme",
    relay_fallback: "Bağlantı kurtarma",
  },
  healthNoticeDamagedTitle: "Bazı yerel veriler hasarlı",
  healthNoticeDamaged:
    "Bazı bölümler çalışmayabilir. Kurtarma kelimelerinle geri yüklersen düzelir.",
  healthNoticeFullTitle: "Depolama dolu",
  healthNoticeFull: "Yeni dosyalar saklanabilsin diye biraz yer aç.",
  healthNoticeStoppedTitle: "Bir arka plan hizmeti durdu",
  healthNoticeStopped: "Yappers yeniden başlayana kadar mesajlar gecikebilir.",
};
