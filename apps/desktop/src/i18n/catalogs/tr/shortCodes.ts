import type { MessageCatalog } from "../../types";

/**
 * The words for a short-code failure (plan slice FF1), or null for any other
 * code; People's and Spaces' error messages ask this first.
 */
export function shortCodeErrorMessage(code: string): string | null {
  switch (code) {
    case "code_malformed":
      return "Bu bir kod değil. Kod 10 harf ve rakamdan oluşur, örneğin 4XH2K-9MQ7R.";
    case "code_not_found":
      return "Bu kodu paylaşan kimse yok. Kodu kontrol edip yeniden dene.";
    case "code_expired":
      return "Bu kodun süresi dolmuş. Yeni bir kod iste.";
    case "code_unreachable":
      return "Kod kaydına şu an ulaşılamıyor. Yeniden dene.";
    case "code_wrong_kind":
      return "Bu kod başka bir şey için: arkadaş kodu Kişi ekle'ye, Space kodu Katıl'a girilir.";
    case "own_friend_code":
      return "Bu senin kendi kodun.";
    case "code_target_changed":
      return "Bu kod artık başka bir yeri gösteriyor. Yeniden bak.";
    case "space_codes_full":
      return "Çok fazla davet kodu paylaşıyorsun. Artık gerekmeyen birini iptal et.";
    case "member_friend_code_unavailable":
      return "Henüz bir arkadaş kodu paylaşmıyor. Kodunu kendisinden iste.";
    case "short_code_failed":
      return "Kod kullanılamadı. Yeniden dene.";
    default:
      return null;
  }
}

export const shortCodesMessages: MessageCatalog["shortCodes"] = {
  scanQr: "QR kodu tara",
  scanFriendTitle: "Arkadaş QR kodunu tara",
  scanSpaceTitle: "Space QR kodunu tara",
  scanPairTitle: "Katılacak cihazın QR kodunu tara",
  scanHint: "Kamerayı QR koduna doğrult. Onaylamadan önce doldurulan alanı kontrol et.",
  scanPermissionDenied: "Tarama için kamera izni gerekiyor. Android uygulama ayarlarından izin ver veya kodu yapıştır.",
  iosScanPermissionDenied: "Tarama için kamera izni gerekiyor. iOS ayarlarından izin ver veya kodu yapıştır.",
  scanTimeout: "Tarayıcı beş dakika sonra kapandı. Yeniden açabilirsin.",
  scanUnavailable: "Kamera tarama yapamadı. Yeniden dene veya kodu yapıştır.",
  scanUnsupported: "Bu QR kodu bu alana ait değil. Uygun arkadaş, Space veya cihaz kodunu tara.",
  friendCodeTitle: "Arkadaş kodun",
  friendCodeDetail: "Bu koda sahip herkes sana arkadaşlık isteği gönderebilir. Kod her gün değişir.",
  friendCodePreparing: "Arkadaş kodun hazırlanıyor…",
  friendCodeRetry: "Yeniden dene",
  connecting: "Bağlanıyor…",
  friendCodeQrTitle: "Arkadaş kodu QR",
  friendCodeQrDetail: "Bu QR'ın süresi dolmaz. Yalnızca haber almak istediğin kişilerle paylaş.",
  friendLinkLabel: "Arkadaş bağlantısı",
  changeLink: "Bağlantıyı değiştir",
  changeLinkTitle: "Arkadaş bağlantın değişsin mi?",
  changeLinkDetail:
    "Şu anki bağlantın ve QR'ın birkaç dakika içinde çalışmaz olur; onlara sahip olanların yenilerine ihtiyacı olur. Arkadaşların kalır.",
  copyCode: "Kodu kopyala",
  copied: "Kopyalandı",
  copyFailed: "Panoya kopyalanamadı.",
  showQr: "QR göster",
  codeQr: (code: string) => `${code} için QR`,
  changeCode: "Kodu değiştir",
  changeCodeTitle: "Arkadaş kodun değişsin mi?",
  changeCodeDetail:
    "Şu anki kodun birkaç dakika içinde çalışmaz olur; ona sahip olanların yeni koda ihtiyacı olur. Arkadaşların kalır.",
  changeCodeConfirm: "Kodu değiştir",
  friendFieldLabel: "Arkadaş kodu veya daveti",
  friendFieldHint: "Arkadaş kodu 4XH2K-9MQ7R gibi görünür. Arkadaş bağlantısı ya da uzun davet de olur.",
  findPerson: "Bul",
  previewQuestion: "Beklediğin kişi bu mu?",
  previewUnnamed: "Ad paylaşılmamış",
  friendFieldRequired: "Bir arkadaş kodu gir ya da bir davet yapıştır.",
  wrongKindInFriendField: "Bu bir Space kodu. Kod ya da bağlantıyla katıl'da kullan.",
  spaceFieldLabel: "Davet kodu veya bağlantısı",
  spaceFieldHint: "Kod 7K2P9-QXMAB gibi görünür. Uzun davet ya da katılma bağlantısı da olur.",
  wrongKindInSpaceField: "Bu bir arkadaş kodu. Kişi ekle'de kullan.",
  memberRequestSent: (name: string) => `Arkadaşlık isteği gönderildi: ${name}.`,
  memberRequestFailed: (name: string) => `Arkadaşlık isteği gönderilemedi: ${name}`,
  dismiss: "Kapat",
};
