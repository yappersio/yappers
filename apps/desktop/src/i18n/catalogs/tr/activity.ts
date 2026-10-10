import type {
  ActivityItemSnapshot,
  ActivityDeliveryIssue,
  ActivityDeliveryReason,
  AppSnapshot,
  ContentProviderActivitySnapshot,
  DeliveryActionResponse,
  DeliveryRetryOutcome,
} from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

export const activityMessages: MessageCatalog["activity"] = {
  title: "Ağ etkinliği",
  recentPackets: (count: number) => `Son ${count} paket`,
  showAll: "Tümünü göster",
  allActivity: "Tüm ağ etkinliği",
  filters: "Filtreler",
  directionFilter: "Yön",
  kindFilter: "Tür",
  stateFilter: "Durum",
  filterAll: "Tümü",
  filterIncoming: "Gelen",
  filterOutgoing: "Giden",
  filterDelivery: "İletim",
  filterFriendControl: "Arkadaşlık",
  needsAttention: "İlgi bekliyor",
  clearFilters: "Temizle",
  noFilterMatches: "Yüklenen kayıtlardan hiçbiri bu filtrelerle eşleşmiyor.",
  pageNumber: (page: number) => `Sayfa ${page}`,
  closeActivity: "Etkinliği kapat",
  help: "Ağ Etkinliği Hakkında",
  previous: "Önceki",
  next: "Sonraki",
  empty: "Henüz etkinlik yok.",
  technicalDetails: "Teknik ayrıntılar",
  detailsTitle: "Paket ayrıntısı",
  openDetails: (peerName: string) => `${peerName} için ayrıntıları aç`,
  retry: "Tekrar dene",
  waiting: "Bekliyor",
  waitingGroup: (count: number, peerName: string, morePages: boolean) =>
    `${peerName} için ${morePages ? "en az " : ""}${count} mesaj bekliyor`,
  waitingGroupScope: "Bu sayfada yüklenen mesajlar. Tek tek iletimleri incelemek için grubu açın.",
  deliveryExplanation: "İletim durumu",
  deliveryReason: (reason: ActivityDeliveryReason): string => {
    switch (reason) {
      case "queued": return "Bu cihaz iletimi kuyruğa aldı; henüz kayıtlı bir deneme yok.";
      case "confirmation_pending": return "Kişinin cihazının iletimi doğrulaması bekleniyor.";
      case "confirmation_unverified": return "Gelen yanıt iletimi doğrulamadı.";
      case "peer_unreachable": return "Kişinin cihazıyla bağlantı tamamlanamadı.";
      case "peer_needs_update": return "Kişi bunun için Yappers'ı güncellemeli.";
      case "local_failure": return "Bu denemede iletim tamamlanamadı.";
      case "delivery_stopped": return "Otomatik iletim denemeleri durdu. Gerekirse tekrar göndermek için konuşmayı açın.";
      case "local_receipt_missing": return "Bu cihazda iletim kaydı var, ancak yerel alındı ayrıntıları yok. Kayıt, özgün içeriği içermiyor.";
      case "local_delivery_missing": return "Bu cihazda bu kayıt için yerel iletim ayrıntıları yok.";
      case "cancelled": return "Bu cihazdaki tekrar denemeler iptal edildi.";
      case "expired": return "İletimin tekrar deneme süresi sona erdi.";
      case "none": return "Bu öğe için kayıtlı bir iletim nedeni yok.";
    }
  },
  deliveryRecovery: (recovery: ActivityDeliveryIssue["recovery"]): string => {
    switch (recovery) {
      case "wait": return "Bekleyebilirsiniz; bu cihaz planlanan denemelerine devam edecek.";
      case "retry": return "Bu cihazdan tekrar deneyebilirsiniz.";
      case "open_conversation": return "Burada bulunan mesajları incelemek için konuşmayı açın.";
      case "check_other_device": return "Eksik ayrıntıları tutuyor olabilecek başka bir cihazda konuşmayı kontrol edin.";
      case "none": return "Burada kullanılabilir bir iletim işlemi yok.";
    }
  },
  deliverySource: (source: ActivityDeliveryIssue["source"]): string => source === "local_state"
    ? "Bu cihazın yerel kayıtlarına dayanıyor." : source === "current_attempt"
      ? "Bu elle yapılan denemeden bildirildi." : "Bu cihazda doğrulanmış neden ayrıntıları yok.",
  openConversation: "Konuşmayı aç",
  actionPending: "İletim işlemi sürüyor…",
  lastManualAction: "Son elle yapılan işlem",
  noManualAction: "Bu oturumda elle yapılan bir iletim işlemi kaydedilmedi.",
  targetChanged: "Bu iletim veya hesabı değişti. Devam etmek için güncel ayrıntılarını açın.",
  failureStage: "Denemenin hata aşaması",
  failureStageLabel: (stage: string): string => {
    switch (stage) {
      case "route_authority": return "Ki\u015finin cihaz yolunu do\u011frulama";
      case "connect": return "Ba\u011flanma";
      case "stream": return "Ak\u0131\u015f\u0131 a\u00e7ma";
      case "frame": return "Veriyi g\u00f6nderme";
      case "resource": return "Yerel kaynaklar";
      case "timeout": return "Zaman a\u015f\u0131m\u0131";
      case "receipt_settlement": return "Al\u0131nd\u0131y\u0131 do\u011frulama";
      default: return `Tan\u0131nmayan a\u015fama (${stage})`;
    }
  },
  failureCode: "Denemenin tanı kodu",
  retryOutcome: (outcome: DeliveryRetryOutcome["outcome"] | null): string => {
    switch (outcome) {
      case "delivered": return "Denendi: kişinin cihazı iletimi doğruladı.";
      case "still_waiting": return "Denendi: iletim doğrulaması hâlâ bekleniyor.";
      case "mailbox_queued": return "Denendi: posta kutusuna kopya kuyruğa alındı; iletim henüz doğrulanmadı.";
      case "not_attempted": return "Bu istek için bir iletim denemesi yapılmadı.";
      case "unavailable": return "Bu isteğin kesin sonucu kullanılamıyor.";
      case null: return "İstek, bu iletim için doğrulanmış bir sonuç olmadan döndü.";
    }
  },
  cancelDelivery: "İletimi iptal et",
  confirmCancel: "Bu iletim iptal edilsin mi?",
  confirmCancelDescription: (peerName: string) => `Bu cihazın ${peerName} için tekrar denemelerini durdurun ve varsa kuyruktaki posta kutusu kopyasını kaldırmayı deneyin. Alınmış bir kopya geri çağrılamaz.`,
  keep: "Sakla",
  retryPending: "Tekrar deneme isteği beklemede.",
  retryResult: (delivered: number, deferred: number) => {
    if (delivered > 0) {
      return `Tekrar deneme istendi. ${delivered} doğrulanmış iletim sonucu kaydedildi.`;
    }
    if (deferred > 0) {
      return "Tekrar deneme istendi. İletim beklemede kalıyor.";
    }
    return "Tekrar deneme istendi. Etkinlik doğrulaması bekleniyor.";
  },
  cancelResult: (
    state: DeliveryActionResponse["state"],
    mailboxDelete: DeliveryActionResponse["mailboxDelete"],
  ) => {
    const local =
      state === "cancelled"
        ? "Yerel tekrar denemeler iptal edildi."
        : "İptal istendi; yerel sonuç henüz doğrulanmadı.";
    switch (mailboxDelete) {
      case "not_queued":
        return `${local} Posta kutusuna kopya kuyruğa alınmamıştı.`;
      case "deleted":
        return `${local} Kuyruğa alınan posta kutusu kopyası silindi.`;
      case "failed":
        return `${local} Posta kutusu kopyası silinemedi; eş yine de alabilir.`;
      case null:
        return local;
    }
  },
  actionError: (code: string) => {
    switch (code) {
      case "delivery_not_retryable":
        return "Bu iletim artık tekrar denenemez.";
      case "delivery_action_failed":
        return "İletim işlemi tamamlanamadı.";
      case "backend_unavailable":
        return "İletim kontrolleri geçici olarak kullanılamıyor.";
      default:
        return "Bu iletim işlemi tamamlanamadı.";
    }
  },
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "unconfigured":
        return "Ağ yapılandırılmamış";
      case "waiting_for_account":
        return "Hesap bekleniyor";
      case "starting":
        return "Yerel ağ başlatılıyor";
      case "ready":
        return "Yerel ağ hizmeti çalışıyor";
      case "error":
        return "Yerel ağ hizmeti ilgi bekliyor";
      case "stopped":
        return "Yerel ağ hizmeti durduruldu";
    }
  },
  packetId: "Paket kimliği",
  deliveryId: "İletim kimliği",
  contentType: "İçerik türü",
  size: "Boyut",
  localRecordDevice: "Yerel kayıt cihazı",
  attempt: "Deneme",
  lastAttempt: "Son deneme",
  nextAttempt: "Sonraki deneme",
  terminalTime: "Sonlanma zamanı",
  outgoingContent: "Giden içerik",
  direction: (direction: ActivityItemSnapshot["direction"]) =>
    direction === "incoming" ? "Gelen" : "Giden",
  packetKind: (kind: ActivityItemSnapshot["packetKind"]): string => {
    switch (kind) {
      case "generic":
        return "Doğrudan mesaj";
      case "friend_request":
        return "Arkadaşlık isteği";
      case "friend_decision":
        return "Arkadaşlık kararı";
    }
  },
  state: (state: ActivityItemSnapshot["state"] | "waiting" | "cancelled"): string => {
    switch (state) {
      case "sent":
        return "Gönderildi";
      case "pending":
        return "Beklemede";
      case "waiting":
        return "Bekliyor";
      case "cancelled":
        return "İptal edildi";
      case "retrying":
        return "Tekrar deneniyor";
      case "received":
        return "Alındı";
      case "failed":
        return "Başarısız";
      case "expired":
        return "Süresi doldu";
      case "unavailable":
        return "Kullanılamıyor";
      case "ignored":
        return "Yok sayıldı";
      case "blocked":
        return "Engellendi";
    }
  },
  providerOutcome: (outcome: ContentProviderActivitySnapshot["outcome"]): string => {
    switch (outcome) {
      case "accepted":
        return "Gönderildi";
      case "connected":
        return "Bağlandı";
      case "rejected":
        return "Reddedildi";
      case "rate_limited":
        return "Hız sınırlandı";
      case "timed_out":
        return "Zaman aşımına uğradı";
      case "retry_scheduled":
        return "Tekrar deneme zamanlandı";
      case "transport_error":
        return "Bağlantı hatası";
      case "malformed":
      case "invalid_signature":
        return "Geçersiz istek";
    }
  },
  error: (code: string): string => {
    switch (code) {
      case "store_unavailable":
        return "Yerel kayıtlar okunamadı.";
      case "account_not_ready":
        return "Hesap hazır değil.";
      case "delivery_not_retryable":
        return "Bu iletim artık tekrar denenemez.";
      case "delivery_action_failed":
        return "İletim işlemi tamamlanamadı.";
      default:
        return "Etkinlik yüklenemedi.";
    }
  },
};
