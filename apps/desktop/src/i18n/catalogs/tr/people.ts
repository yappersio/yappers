import { commandErrorMessage } from "../../commandErrors";
import type { ContactSnapshot } from "../../../bridge/backend";
import type { MessageCatalog } from "../../types";




export const peopleMessages: MessageCatalog["people"] = {
  restoreWaiting: "Geri yüklenen kişinin doğrulanması bekleniyor.",
  unnamedFriend: (tag: string) => `Arkadaş ${tag}`,
  unnamedPerson: (tag: string) => `Kişi ${tag}`,
  botBadge: "BOT",
  botBadgeLabel: "Bot",
  botBadgeHelp: "Otomatik bir hesap. Buradaki mesajları bir üye gibi okur ve gönderir.",
  aiBadge: "YZ",
  aiBadgeLabel: "Bir yapay zeka yönetiyor",
  aiBadgeHelp: "Bu botu bir yapay zeka modeli yönetiyor. Botun burada okuyabildikleri, modeli çalıştıran şirkete gönderilebilir. Space'in sahibi veya bir Yönetici buna izin verdi ve durdurabilir.",
  title: "Kişiler",
  addFriend: "Arkadaş ekle",
  friendInvite: "Arkadaş daveti",
  prepareFriendInvite: "Arkadaş davetini yeniden dene",
  friendInviteUnavailable: "Arkadaş daveti hazırlanamadı.",
  friendInvitePreparing: "Arkadaş daveti hazırlanıyor…",
  showFriendInviteQr: "QR kodunu göster",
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
    `${name} engellensin mi? İstekleri ve mesajları reddedilir. Ortak bir Space'te mesajlarını görmeye devam edebilir ve seni diğer üyeler üzerinden duyabilir.`,
  blockContactBoundary: "Bu cihazdaki mesaj geçmişi silinmez.",
  unblock: "Engeli kaldır",
  blockMemberTitle: (name: string) => `${name} engellensin mi?`,
  blockMemberDetail:
    "Mesajları gizlenir, onu duymazsın ve arkadaşlık biter. Ona haber verilmez. Ortak bir Space'te mesajlarını görmeye devam edebilir ve seni diğer üyeler üzerinden duyabilir.",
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
  relationshipError: (code: string) =>
    commandErrorMessage("tr", code, "people.relationshipError"),
  emptyAcceptedTitle: "Henüz arkadaşın yok",
  emptyAcceptedDetail: "Arkadaş kodunu paylaş ya da birini koduyla ekle.",
  emptyAcceptedOr: "VEYA",
  emptyPendingTitle: "Bekleyen istek yok",
  emptyPendingDetail: "Gönderdiğin ve aldığın arkadaşlık istekleri burada bekler.",
  emptyIgnoredTitle: "Yok saydığın kimse yok",
  emptyIgnoredDetail: "Yok saydığın istekler burada durur.",
  emptyBlockedTitle: "Engellediğin kimse yok",
  emptyBlockedDetail: "Engellediğin kişiler sana mesaj ya da istek gönderemez.",
  noSearchResults: "Bu grupta eşleşen kişi yok.",
  profileRequiredForRequest:
    "Arkadaşlık isteği göndermeden önce profilini oluştur.",
  requestNotice: {
    queued: {
      title: "İstek henüz gönderilmedi",
      detail: "Çevrimiçi olunca gider. Yappers açık kalsın.",
    },
    retry_later: {
      title: "Şu an istek kabul edemiyor",
      detail: "Yappers isteğini sonra yeniden gönderir.",
    },
  },
  sendRequest: "İstek gönder",
  requestSent: "İstek gönderildi",
  askForFriendCode: "Arkadaş kodunu iste",
  sendingRequest: "Gönderiliyor…",
  preparingRequest: "İstek hazırlanıyor…",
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
  zoomPhoto: "Profil fotoğrafını büyüt",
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
    bannedBefore: "Daha önce burada yasaklandı",
    removedBefore: "Daha önce buradan çıkarıldı",
    noteLabel: "Notu",
    notFriendLabel: (name: string) => `Başka hesap — arkadaşın ${name} ile aynı ad`,
    sameNameMember: "Burada aynı adda bir üye var",
  },
  contextEmpty: "Bir kişiyi seç, profili burada görünsün.",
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
