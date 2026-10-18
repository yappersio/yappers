import { commandErrorMessage } from "../../commandErrors";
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
  filterDelivery: "Teslim",
  filterFriendControl: "Arkadaşlık",
  needsAttention: "Sorunlu",
  clearFilters: "Temizle",
  noFilterMatches: "Yüklenen kayıtlarda bu filtrelere uyan yok.",
  pageNumber: (page: number) => `Sayfa ${page}`,
  closeActivity: "Etkinliği kapat",
  help: "Ağ etkinliği hakkında",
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
  waitingGroupScope: "Bu sayfada yüklenen mesajlar. Tek tek görmek için grubu aç.",
  deliveryExplanation: "Teslim durumu",
  deliveryReason: (reason: ActivityDeliveryReason): string => {
    switch (reason) {
      case "queued": return "Sırada; henüz deneme yapılmadı.";
      case "confirmation_pending": return "Karşı cihazın teslimi onaylaması bekleniyor.";
      case "confirmation_unverified": return "Gelen yanıt teslimi onaylamadı.";
      case "peer_unreachable": return "Karşı cihaza bağlanılamadı.";
      case "peer_needs_update": return "Karşı tarafın Yappers'ı güncellemesi gerekiyor.";
      case "local_failure": return "Bu denemede teslim edilemedi.";
      case "delivery_stopped": return "Otomatik denemeler durdu. Tekrar göndermek için sohbeti aç.";
      case "local_receipt_missing": return "Teslim kaydı var ama bu cihazda alındı bilgisi yok. Kayıt mesajın içeriğini tutmaz.";
      case "local_delivery_missing": return "Bu cihazda bu kaydın teslim bilgisi yok.";
      case "cancelled": return "Bu cihazdaki denemeler iptal edildi.";
      case "expired": return "Deneme süresi doldu.";
      case "none": return "Bu öğe için kayıtlı bir neden yok.";
    }
  },
  deliveryRecovery: (recovery: ActivityDeliveryIssue["recovery"]): string => {
    switch (recovery) {
      case "wait": return "Bekleyebilirsin; bu cihaz denemeye devam edecek.";
      case "retry": return "Bu cihazdan tekrar deneyebilirsin.";
      case "open_conversation": return "Mesajları görmek için sohbeti aç.";
      case "check_other_device": return "Eksik bilgiler başka bir cihazında olabilir; sohbete oradan bak.";
      case "none": return "Burada yapılacak bir şey yok.";
    }
  },
  deliverySource: (source: ActivityDeliveryIssue["source"]): string => source === "local_state"
    ? "Bu cihazın kayıtlarına göre." : source === "current_attempt"
      ? "Bu denemenin sonucuna göre." : "Bu cihazda doğrulanmış neden bilgisi yok.",
  openConversation: "Sohbeti aç",
  actionPending: "İşlem sürüyor…",
  lastManualAction: "Son işlemin",
  noManualAction: "Bu oturumda teslim için bir işlem yapmadın.",
  targetChanged: "Bu teslim ya da hesabı değişti. Devam etmek için güncel ayrıntıları aç.",
  failureStage: "Hatanın aşaması",
  failureStageLabel: (stage: string): string => {
    switch (stage) {
      case "route_authority": return "Karşı cihazın yolunu doğrulama";
      case "connect": return "Bağlanma";
      case "stream": return "Akışı açma";
      case "frame": return "Veriyi gönderme";
      case "resource": return "Yerel kaynaklar";
      case "timeout": return "Zaman aşımı";
      case "receipt_settlement": return "Alındıyı doğrulama";
      default: return `Bilinmeyen aşama (${stage})`;
    }
  },
  failureCode: "Hata kodu",
  retryOutcome: (outcome: DeliveryRetryOutcome["outcome"] | null): string => {
    switch (outcome) {
      case "delivered": return "Denendi: karşı cihaz teslimi onayladı.";
      case "still_waiting": return "Denendi: onay hâlâ bekleniyor.";
      case "mailbox_queued": return "Denendi: kopya posta kutusuna bırakıldı; teslim henüz onaylanmadı.";
      case "not_attempted": return "Bu istek için deneme yapılmadı.";
      case "unavailable": return "Bu isteğin sonucu bilinmiyor.";
      case null: return "İstek doğrulanmış bir sonuç olmadan döndü.";
    }
  },
  cancelDelivery: "Teslimi iptal et",
  confirmCancel: "Teslim iptal edilsin mi?",
  confirmCancelDescription: (peerName: string) => `Bu cihaz ${peerName} için denemeyi bırakır ve varsa posta kutusundaki kopyayı silmeyi dener. Alınmış bir kopya geri alınamaz.`,
  keep: "Devam etsin",
  retryPending: "Tekrar deneniyor.",
  retryResult: (delivered: number, deferred: number) => {
    if (delivered > 0) {
      return `Tekrar denendi. ${delivered} teslim onaylandı.`;
    }
    if (deferred > 0) {
      return "Tekrar denendi. Teslim hâlâ bekliyor.";
    }
    return "Tekrar denendi. Onay bekleniyor.";
  },
  cancelResult: (
    state: DeliveryActionResponse["state"],
    mailboxDelete: DeliveryActionResponse["mailboxDelete"],
  ) => {
    const local =
      state === "cancelled"
        ? "Denemeler iptal edildi."
        : "İptal istendi; sonuç henüz belli değil.";
    switch (mailboxDelete) {
      case "not_queued":
        return `${local} Posta kutusunda kopya yoktu.`;
      case "deleted":
        return `${local} Posta kutusundaki kopya silindi.`;
      case "failed":
        return `${local} Posta kutusundaki kopya silinemedi; karşı taraf yine de alabilir.`;
      case null:
        return local;
    }
  },
  actionError: (code: string) => commandErrorMessage("tr", code, "activity.actionError"),
  networkState: (
    state: AppSnapshot["backend"]["network"]["state"],
  ): string => {
    switch (state) {
      case "unconfigured":
        return "Ağ kurulmadı";
      case "waiting_for_account":
        return "Hesap bekleniyor";
      case "starting":
        return "Ağ başlatılıyor";
      case "ready":
        return "Ağ çalışıyor";
      case "error":
        return "Ağda sorun var";
      case "stopped":
        return "Ağ durdu";
    }
  },
  packetId: "Paket kimliği",
  deliveryId: "Teslim kimliği",
  contentType: "İçerik türü",
  size: "Boyut",
  localRecordDevice: "Kaydı tutan cihaz",
  attempt: "Deneme",
  lastAttempt: "Son deneme",
  nextAttempt: "Sonraki deneme",
  terminalTime: "Bitiş zamanı",
  outgoingContent: "Giden içerik",
  direction: (direction: ActivityItemSnapshot["direction"]) =>
    direction === "incoming" ? "Gelen" : "Giden",
  packetKind: (kind: ActivityItemSnapshot["packetKind"]): string => {
    switch (kind) {
      case "generic":
        return "Özel mesaj";
      case "friend_request":
        return "Arkadaşlık isteği";
      case "friend_decision":
        return "Arkadaşlık yanıtı";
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
        return "Hız sınırına takıldı";
      case "timed_out":
        return "Zaman aşımı";
      case "retry_scheduled":
        return "Tekrar denenecek";
      case "transport_error":
        return "Bağlantı hatası";
      case "malformed":
      case "invalid_signature":
        return "Geçersiz istek";
    }
  },
  error: (code: string): string => commandErrorMessage("tr", code, "activity.error"),
};
