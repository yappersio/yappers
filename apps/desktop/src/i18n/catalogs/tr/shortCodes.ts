import type { MessageCatalog } from "../../types";

/**
 * The words for a short-code failure (plan slice FF1), or null for any other
 * code; People's and Spaces' error messages ask this first.
 */
export function shortCodeErrorMessage(code: string): string | null {
  switch (code) {
    case "code_malformed":
      return "Bu bir kod değil. Kod 8 ya da 10 harf ve rakamdan oluşur, örneğin 7K2P-9QXM.";
    case "code_not_found":
      return "Bu kodu paylaşan kimse yok. Kodu kontrol edip yeniden dene.";
    case "code_expired":
      return "Bu kodun süresi dolmuş. Yeni bir kod iste.";
    case "code_unreachable":
      return "Kod kaydına şu an ulaşılamıyor. Yeniden dene.";
    case "code_wrong_kind":
      return "Bu kod başka bir şey için: arkadaş kodu Kişi ekle'ye, Space kodu Katıl'a girilir.";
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
  friendCodeTitle: "Arkadaş kodun",
  friendCodeDetail: "Bu koda sahip herkes sana arkadaşlık isteği gönderebilir.",
  friendCodePreparing: "Arkadaş kodun hazırlanıyor…",
  friendCodeRetry: "Yeniden dene",
  friendCodeQrTitle: "Arkadaş kodu QR",
  friendCodeQrDetail: "Bu QR'ı yalnızca haber almak istediğin kişilerle paylaş.",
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
  spaceCodeTitle: "Davet kodu",
  spaceCodePreparing: "Davet kodu hazırlanıyor…",
  spaceCodeRetry: "Yeniden dene",
  spaceCodeExpires: (date: string) => `${date} tarihine kadar geçerli`,
  copyLongLink: "Uzun bağlantıyı kopyala",
  longLinkCopied: "Uzun bağlantı kopyalandı",
  revokeCode: "Kodu iptal et",
  revokeTitle: "Bu davet kodu iptal edilsin mi?",
  revokeDetail: "Birkaç dakika içinde çalışmaz olur. Yenisini oluşturabilirsin.",
  revokeConfirm: "İptal et",
  revoked: "Kod iptal edildi.",
  newCode: "Yeni kod",
  friendFieldLabel: "Arkadaş kodu veya daveti",
  friendFieldHint: "Arkadaş kodu 4XH2K-9MQ7R gibi görünür. Uzun arkadaş daveti de olur.",
  friendFieldRequired: "Bir arkadaş kodu gir ya da bir davet yapıştır.",
  wrongKindInFriendField: "Bu bir Space kodu. Kod ya da bağlantıyla katıl'da kullan.",
  spaceFieldLabel: "Davet kodu veya bağlantısı",
  spaceFieldHint: "Kod 7K2P-9QXM gibi görünür. Uzun davet ya da katılma bağlantısı da olur.",
  wrongKindInSpaceField: "Bu bir arkadaş kodu. Kişi ekle'de kullan.",
  memberRequestSent: (name: string) => `Arkadaşlık isteği gönderildi: ${name}.`,
  memberRequestFailed: (name: string) => `Arkadaşlık isteği gönderilemedi: ${name}`,
  dismiss: "Kapat",
};
