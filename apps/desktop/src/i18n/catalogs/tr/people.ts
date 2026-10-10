import type { ContactSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";

import { platformVaultErrorMessage } from "./feedback";
import { shortCodeErrorMessage } from "./shortCodes";

export const peopleMessages: MessageCatalog["people"] = {
  title: "Kişiler",
  addFriend: "Kişi ekle",
  friendInvite: "Arkadaş daveti",
  prepareFriendInvite: "Tekrar dene",
  friendInviteUnavailable: "Arkadaş daveti hazırlanamadı.",
  friendInvitePreparing: "Arkadaş daveti hazırlanıyor…",
  showFriendInviteQr: "Davet QR kodu",
  friendInviteQr: "Arkadaş daveti QR kodu",
  friendInviteQrDetail:
    "Bu QR kodunu yalnızca bağlantı kurmak istediğin kişiyle paylaş.",
  search: "Kişi ara",
  searchResults: "Kişi arama sonuçları",
  searchResultCount: (count: number) => `${count} sonuç`,
  actions: "Eylemler",
  addUsingFriendInvite: "Bu davetle ekle",
  pending: "Beklemede",
  accepted: "Arkadaşlar",
  incomingRequestCount: (count: number) => `${count} gelen istek`,
  ignored: "Yok sayıldı",
  blocked: "Engellendi",
  accept: "Kabul et",
  ignore: "Yok say",
  block: "Engelle",
  blockEllipsis: "Engelle…",
  message: "Mesaj",
  messagePerson: (name: string) => `${name} kişisine mesaj gönder`,
  acceptPerson: (name: string) => `${name} kişisini kabul et`,
  blockPerson: (name: string) => `${name} kişisini engelle`,
  moreActions: (name: string) => `${name} için diğer eylemler`,
  blockContactTitle: "Kişiyi engelle",
  blockContactDetail: (name: string) =>
    `${name} engellensin mi? Bu kişiden gelecek ileriki bağlantı istekleri ve mesajlar reddedilecek.`,
  blockContactBoundary: "Bu, saklanan yerel mesaj geçmişini silmez.",
  unblock: "Engeli kaldır",
  blockMemberTitle: (name: string) => `${name} engellensin mi?`,
  blockMemberDetail:
    "Mesajları daraltılır, seste onu duymazsın ve istekleri reddedilir. Arkadaşlığınız biter. Ona haber verilmez. Engeli Kişiler'den kaldırabilirsin.",
  blockMemberAlready: "Bu kişi zaten engelli.",
  unblockPerson: (name: string) => `${name} kişisinin engelini kaldır`,
  unblockTitle: (name: string) => `${name} kişisinin engeli kaldırılsın mı?`,
  unblockDetail: "Arkadaşlığınız geri gelmez; istersen yeni bir istek gönderebilirsin.",
  unblockNotBlocked: "Bu kişi artık engelli değil.",
  removeFriend: "Arkadaşlıktan çıkar",
  removeFriendTitle: (name: string) => `${name} arkadaşlıktan çıkarılsın mı?`,
  removeFriendDetail:
    "Artık iki tarafta da arkadaş olmayacaksınız. İkiniz de daha sonra yeni bir istek gönderebilirsiniz.",
  removeFriendNotFriend: "Bu kişi artık arkadaşın değil.",
  dismissOutcome: "Kapat",
  relationshipError: (code: string) =>
    platformVaultErrorMessage(code) ?? "Bu işlem tamamlanamadı.",
  emptyAcceptedTitle: "Henüz arkadaşın yok",
  emptyAcceptedDetail: "Arkadaş kodunu paylaş ya da birini koduyla ekle.",
  emptyPendingTitle: "Bekleyen istek yok",
  emptyPendingDetail: "Gönderdiğin ve aldığın arkadaşlık istekleri burada bekler.",
  emptyIgnoredTitle: "Yok saydığın kimse yok",
  emptyIgnoredDetail: "Yok saydığın istekler burada, gözden uzak durur.",
  emptyBlockedTitle: "Engellediğin kimse yok",
  emptyBlockedDetail: "Engellediğin kişiler sana mesaj ya da istek gönderemez.",
  noSearchResults: "Bu grupta eşleşen kişi yok.",
  profileRequiredForRequest:
    "Arkadaşlık isteği göndermeden önce bir hesap profili ayarla.",
  requestPending: "Kalıcı arkadaşlık isteği gönderiliyor",
  requestPendingDetail:
    "Ağ hizmeti hazır olmasa bile deneme kuyruğa alınabilir.",
  requestFailed: "Arkadaşlık isteği denemesi başarısız oldu",
  requestOutcomeTitle: (
    kind: "direct_verified" | "mailbox_submitted" | "deferred" | "retry_later" | "degraded",
  ): string => {
    switch (kind) {
      case "direct_verified":
        return "İstek alındısı doğrulandı";
      case "mailbox_submitted":
        return "İstek posta kutusuna gönderildi";
      case "deferred":
        return "İstek tekrar deneme için kuyruğa alındı";
      case "retry_later":
        return "Şu an istek alamıyor";
      case "degraded":
        return "İstek sonucu ilgi bekliyor";
    }
  },
  requestOutcomeDetail: (
    kind: "direct_verified" | "mailbox_submitted" | "deferred" | "retry_later" | "degraded",
  ): string => {
    switch (kind) {
      case "direct_verified":
        return "Alıcı bu isteğin alındığını doğruladı.";
      case "mailbox_submitted":
        return "Gönderildi ve teslim alma için kuyruğa alındı. Alıcıya iletim doğrulanmadı.";
      case "deferred":
        return "Yerel tekrar deneme sorumluluğu etkin kalmaya devam ediyor.";
      case "retry_later":
        return "İstek listesi dolu. Yappers isteğini daha sonra yeniden gönderecek.";
      case "degraded":
        return "Deneme, bozulmuş veya eksik bir durumla sonuçlandı.";
    }
  },
  durableOutboxPending: "Kalıcı giden kutusunda hâlâ bekleyen iş var.",
  requestIssue: (
    issue:
      | "receipt_unverified"
      | "delivery_state_degraded"
      | "network_refresh_failed"
      | "friend_invite_preparation_failed",
  ): string => {
    switch (issue) {
      case "receipt_unverified":
        return "Doğrudan bir alındı doğrulanmadı.";
      case "delivery_state_degraded":
        return "İletim durumu bozulmuş.";
      case "network_refresh_failed":
        return "Ağ durumu yenilemesi başarısız oldu.";
      case "friend_invite_preparation_failed":
        return "Yerel arkadaş daveti hazırlığı başarısız oldu.";
    }
  },
  sendRequest: "İstek gönder",
  sendingRequest: "Gönderiliyor…",
  requestSources: {
    groupTitle: "Arkadaşlık istekleri",
    groupDescription: "Sana kimler arkadaşlık isteği gönderebilir.",
    withCode: "Kodum olanlar",
    withCodeDescription: "Kodunu, bağlantını veya QR kodunu verdiğin herkes.",
    fromSpaces: "Ortak Alanlardaki üyeler",
    fromSpacesDescription: "Alanlarından birindeki herkes.",
    loadFailed: "Bu ayar okunamadı.",
    saveFailed: "Bu değişiklik kaydedilmedi.",
  },
  aboutLabel: "Hakkında",
  accountIdLabel: "Hesap kimliği",
  contextEmpty: "Profilini burada görmek için bir kişi seç.",
  contactState: (state: ContactSnapshot["state"]): string => {
    switch (state) {
      case "pending":
        return "Beklemede";
      case "accepted":
        return "Arkadaş";
      case "ignored":
        return "Yok sayıldı";
      case "blocked":
        return "Engellendi";
    }
  },
  error: (code: string): string => {
    const platformVaultError = platformVaultErrorMessage(code);
    if (platformVaultError !== null) return platformVaultError;
    const shortCodeError = shortCodeErrorMessage(code);
    if (shortCodeError !== null) return shortCodeError;
    switch (code) {
      case "invalid_friend_invite":
        return "Arkadaş daveti geçersiz.";
      case "friend_network_unavailable":
        return "Bağlantı hazır değil.";
      case "friend_request_retry_later":
        return "İstek listesi dolu. Yappers isteğini daha sonra yeniden gönderecek.";
      case "friend_limit_reached":
        return "Arkadaş sınırına ulaştın (3.000). Yeni biri eklemek için bir arkadaşını çıkar.";
      case "friend_invite_service_unreachable":
        return "Kişisel posta kutuna ulaşılamadı. Yappers'ı açık tut ve tekrar dene.";
      case "friend_invite_registration_rejected":
        return "Kişisel posta kutun kaydı reddetti. Kendini toparladıktan sonra tekrar dene.";
      case "friend_invite_preparation_failed":
        return "Arkadaş daveti hazırlanamadı.";
      case "clipboard_write_failed":
        return "Arkadaş daveti kopyalanamadı.";
      case "profile_required_for_friend_request":
        return "İstek göndermeden önce bir hesap profili ayarla.";
      case "friend_request_on_probation":
        return "Yeni üyeler buradan biraz sonra arkadaşlık isteği gönderebilir.";
      case "friend_request_setting_unavailable":
        return "Bu değişiklik kaydedilmedi.";
      case "display_name_too_long":
        return "Görünen ad çok uzun.";
      case "invalid_display_name":
        return "Görünen ad boş olamaz.";
      case "profile_text_too_long":
        return "Profil metni çok uzun.";
      case "profile_update_failed":
        return "Profil kaydedilemedi.";
      case "profile_refresh_pending":
        return "Profil kaydedildi. Görünüm yenileniyor.";
      case "invalid_profile_status":
        return "Durumda geçersiz bir karakter var.";
      case "profile_status_too_long":
        return "Durum çok uzun.";
      case "profile_status_uncommitted":
        return "Kaydetmeden önce özel durumu seç veya temizle.";
      default:
        return "İşlem tamamlanamadı.";
    }
  },
};
