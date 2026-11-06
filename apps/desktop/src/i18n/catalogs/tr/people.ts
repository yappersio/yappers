import { commandErrorMessage } from "../../commandErrors";
import type { ContactSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";




export const peopleMessages: MessageCatalog["people"] = {
  restoreWaiting: "Geri yüklenen kişinin doğrulanması bekleniyor.",
  title: "Kişiler",
  addFriend: "Arkadaş ekle",
  friendInvite: "Arkadaş daveti",
  prepareFriendInvite: "Tekrar dene",
  friendInviteUnavailable: "Arkadaş daveti hazırlanamadı.",
  friendInvitePreparing: "Arkadaş daveti hazırlanıyor…",
  showFriendInviteQr: "Davet QR kodu",
  friendInviteQr: "Arkadaş daveti QR kodu",
  friendInviteQrDetail:
    "Bu QR kodunu yalnızca arkadaş olmak istediğin kişiyle paylaş.",
  search: "Kişi ara",
  searchResults: "Kişi arama sonuçları",
  searchResultCount: (count: number) => `${count} sonuç`,
  actions: "İşlemler",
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
  moreActions: (name: string) => `${name} için diğer işlemler`,
  blockContactTitle: "Kişiyi engelle",
  blockContactDetail: (name: string) =>
    `${name} engellensin mi? İstekleri ve mesajları reddedilir.`,
  blockContactBoundary: "Bu cihazdaki mesaj geçmişi silinmez.",
  unblock: "Engeli kaldır",
  blockMemberTitle: (name: string) => `${name} engellensin mi?`,
  blockMemberDetail:
    "Mesajları gizlenir, onu duymazsın ve arkadaşlık biter. Ona haber verilmez.",
  blockMemberAlready: "Bu kişi zaten engelli.",
  unblockPerson: (name: string) => `${name} kişisinin engelini kaldır`,
  unblockTitle: (name: string) => `${name} kişisinin engeli kaldırılsın mı?`,
  unblockDetail: "Arkadaşlık geri gelmez; istersen yeni istek gönderebilirsin.",
  unblockNotBlocked: "Bu kişi artık engelli değil.",
  removeIgnored: "Kaldır",
  removeIgnoredPerson: (name: string) => `${name} kişisinin isteğini kaldır`,
  removeIgnoredTitle: "Bu istek kaldırılsın mı?",
  removeIgnoredDetail: (name: string) => `${name} daha sonra yeni bir istek gönderebilir.`,
  removeIgnoredGone: "Bu istek artık yok sayılmıyor.",
  removeFriend: "Arkadaşlıktan çıkar",
  removeFriendTitle: (name: string) => `${name} arkadaşlıktan çıkarılsın mı?`,
  removeFriendDetail:
    "İki taraf için de arkadaşlık biter. Sonra yeniden istek gönderebilirsin.",
  removeFriendNotFriend: "Bu kişi artık arkadaşın değil.",
  dismissOutcome: "Kapat",
  relationshipError: (code: string) =>
    commandErrorMessage("tr", code, "people.relationshipError"),
  emptyAcceptedTitle: "Henüz arkadaşın yok",
  emptyAcceptedDetail: "Arkadaş kodunu paylaş ya da birini koduyla ekle.",
  emptyPendingTitle: "Bekleyen istek yok",
  emptyPendingDetail: "Gönderdiğin ve aldığın arkadaşlık istekleri burada bekler.",
  emptyIgnoredTitle: "Yok saydığın kimse yok",
  emptyIgnoredDetail: "Yok saydığın istekler burada durur.",
  emptyBlockedTitle: "Engellediğin kimse yok",
  emptyBlockedDetail: "Engellediğin kişiler sana mesaj ya da istek gönderemez.",
  noSearchResults: "Bu grupta eşleşen kişi yok.",
  profileRequiredForRequest:
    "Arkadaşlık isteği göndermeden önce profilini oluştur.",
  requestPending: "İstek gönderiliyor…",
  requestPendingDetail:
    "Ağ hazır olana kadar bu cihazda bekleyebilir.",
  requestFailed: "İstek gönderilemedi",
  requestOutcomeTitle: (
    kind: "direct_verified" | "mailbox_submitted" | "deferred" | "direct_only" | "retry_later" | "degraded",
  ): string => {
    switch (kind) {
      case "direct_verified":
        return "İstek teslim edildi";
      case "mailbox_submitted":
        return "İstek posta kutusunda";
      case "direct_only":
        return "Arkadaşın bekleniyor";
      case "deferred":
        return "İstek sıraya alındı";
      case "retry_later":
        return "Şu an istek alamıyor";
      case "degraded":
        return "İstekte sorun var";
    }
  },
  requestOutcomeDetail: (
    kind: "direct_verified" | "mailbox_submitted" | "deferred" | "direct_only" | "retry_later" | "degraded",
  ): string => {
    switch (kind) {
      case "direct_verified":
        return "Karşı taraf isteği aldı.";
      case "mailbox_submitted":
        return "Posta kutusunda bekliyor; henüz onaylanmadı.";
      case "direct_only":
        return "Arkadaşının çevrimiçi olması gerekiyor. Yappers açık kalsın; tekrar deneyeceğiz.";
      case "deferred":
        return "Tekrar denenecek. Yappers açık kalsın.";
      case "retry_later":
        return "İstek listesi dolu. İsteğin sonra tekrar gönderilecek.";
      case "degraded":
        return "Bazı bilgiler kontrol edilemedi. Ayrıntılar aşağıda.";
    }
  },
  durableOutboxPending: "Bu cihazda hâlâ bekleyen bir istek var.",
  requestIssue: (
    issue:
      | "receipt_unverified"
      | "delivery_state_degraded"
      | "network_refresh_failed"
      | "friend_invite_preparation_failed",
  ): string => {
    switch (issue) {
      case "receipt_unverified":
        return "Teslim onaylanmadı.";
      case "delivery_state_degraded":
        return "Teslim durumu okunamadı.";
      case "network_refresh_failed":
        return "Ağ durumu yenilenemedi.";
      case "friend_invite_preparation_failed":
        return "Arkadaş daveti hazırlanamadı.";
    }
  },
  sendRequest: "İstek gönder",
  sendingRequest: "Gönderiliyor…",
  requestSources: {
    groupTitle: "Arkadaşlık istekleri",
    withCode: "Kodum olanlar",
    withCodeDescription: "Kodunu, bağlantını ya da QR kodunu verdiğin herkes.",
    fromSpaces: "Ortak Space'lerdeki üyeler",
    fromSpacesDescription: "Space'lerinden birindeki herkes.",
    loadFailed: "Bu ayar okunamadı.",
    saveFailed: "Bu değişiklik kaydedilmedi.",
  },
  aboutLabel: "Hakkında",
  identity: {
    fieldLabel: "Hesap",
    copyCode: (code: string) => `Hesap kodu ${code}, tam kodu kopyala`,
    fullCode: "Tam kod",
    copied: "Tam hesap kodu kopyalandı",
    copyFailed: "Hesap kodu kopyalanamadı",
    hintsLabel: "Bildiklerin",
    friend: "Arkadaşın",
    blocked: "Engelledin",
    ownLink: "Senin davet bağlantın",
    memberLink: "Davet bağlantısı:",
    unnamedLink: "Bir üyenin davet bağlantısı",
    sharedSpaces: (count: number) => (count === 1 ? "Ortak Space" : "Ortak Space'ler"),
    banned: "Burada yasaklı",
    bannedBefore: "Daha önce burada yasaklandı",
    removedBefore: "Daha önce buradan çıkarıldı",
    noteLabel: "Notu",
    notFriendBefore: "Arkadaşın",
    notFriendAfter: "değil — aynı ad, başka hesap",
    notFriendLabel: (name: string) => `Arkadaşın ${name} değil — aynı ad, başka hesap`,
    sameNameMember: "Burada aynı adda bir üye var",
  },
  contextEmpty: "Profilini görmek için bir kişi seç.",
  contactState: (state: ContactSnapshot["state"]): string => {
    switch (state) {
      case "restoring":
        return "Doğrulama bekleniyor";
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
  error: (code: string): string => commandErrorMessage("tr", code, "people.error"),
};
