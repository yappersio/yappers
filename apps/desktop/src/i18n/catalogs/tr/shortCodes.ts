import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";

/**
 * The words for a short-code failure (plan slice FF1), or null for any other
 * code; People's and Spaces' error messages ask this first.
 */
export function shortCodeErrorMessage(code: string): string | null {
  return code.startsWith("code_") || ["own_friend_code", "space_codes_full", "member_friend_code_unavailable",
    "member_unreachable", "member_invite_timeout", "member_friend_requests_refused", "member_invite_busy",
    "short_code_failed"].includes(code)
    ? commandErrorMessage("tr", code, "shortCodes.shortCodeErrorMessage") : null;
}

export const shortCodesMessages: MessageCatalog["shortCodes"] = {
  scanQr: "QR kodu tara",
  scanFriendTitle: "Arkadaş QR kodunu tara",
  scanSpaceTitle: "Space QR kodunu tara",
  scanPairTitle: "Yeni cihazın QR kodunu tara",
  scanJoinTitle: "Diğer cihazındaki kodu tara",
  scanHint: "Kamerayı QR koduna tut. Onaylamadan önce doldurulan alanı kontrol et.",
  scanPermissionDenied: "Tarama için kamera izni gerekiyor. Android ayarlarından izin ver ya da kodu yapıştır.",
  iosScanPermissionDenied: "Tarama için kamera izni gerekiyor. iOS ayarlarından izin ver ya da kodu yapıştır.",
  scanTimeout: "Tarayıcı beş dakika sonra kapandı. Yeniden açabilirsin.",
  scanUnavailable: "Kamera tarayamadı. Tekrar dene ya da kodu yapıştır.",
  scanUnsupported: "Bu QR kodu burası için değil. Doğru türde kodu tara.",
  friendCodeTitle: "Arkadaş kodun",
  friendCodeDetail: "Bu koda sahip herkes sana arkadaşlık isteği gönderebilir. Kod her gün değişir.",
  friendCodePreparing: "Arkadaş kodun hazırlanıyor…",
  friendCodeRetry: "Tekrar dene",
  codeStepPreparing: "Kodun hazırlanıyor…",
  codeStepPublishing: "Kodun yayınlanıyor…",
  codeSlow: "Normalden uzun sürüyor. Bağlantını kontrol et.",
  connecting: "Ağa bağlanıyor…",
  friendCodeQrTitle: "Arkadaş kodu QR",
  friendCodeQrDetail: "Bu QR'ın süresi dolmaz. Yalnızca arkadaş olmak istediğin kişilerle paylaş.",
  friendLinkLabel: "Arkadaş bağlantısı",
  fullInviteShow: "Tam bağlantı",
  fullInviteHide: "Tam bağlantıyı gizle",
  fullInviteDetail: "Kod bulunamadığında da çalışır.",
  changeLink: "Bağlantıyı değiştir",
  changeLinkTitle: "Bağlantın değişsin mi?",
  changeLinkDetail:
    "Eski bağlantı ve QR kısa süre sonra çalışmaz. Arkadaşların kalır.",
  copyCode: "Kodu kopyala",
  copyLink: "Bağlantıyı kopyala",
  copied: "Kopyalandı",
  copyFailed: "Panoya kopyalanamadı.",
  showQr: "QR göster",
  codeQr: (code: string) => `${code} için QR`,
  changeCode: "Kodu değiştir",
  changeCodeTitle: "Arkadaş kodun değişsin mi?",
  changeCodeDetail:
    "Eski kod kısa süre sonra çalışmaz. Arkadaşların kalır.",
  changeCodeConfirm: "Kodu değiştir",
  friendFieldLabel: "Arkadaş kodu ya da daveti",
  friendFieldHint: "Arkadaş kodu 4XH2K-9MQ7R gibidir ya da YAPPERS: ile başlar. Uzun davet de olur.",
  findPerson: "Bul",
  previewQuestion: "Beklediğin kişi bu mu?",
  messageFriend: "Mesaj gönder",
  previewUnnamed: "Ad paylaşılmamış",
  friendFieldRequired: "Bir arkadaş kodu gir ya da bir davet yapıştır.",
  wrongKindInFriendField: "Bu bir Space kodu. “Kod ya da bağlantıyla katıl”da kullan.",
  spaceFieldLabel: "Davet kodu ya da bağlantı",
  spaceFieldHint: "4XH2K-9MQ7R gibi kısa bir kod, YAPPERS: ile başlayan kod ya da katılma bağlantısı yapıştır.",
  wrongKindInSpaceField: "Bu bir arkadaş kodu. “Arkadaş ekle”de kullan.",
  memberRequestSent: (name: string) => `Arkadaşlık isteği gönderildi: ${name}.`,
  memberRequestFailed: (name: string) => `Arkadaşlık isteği gönderilemedi: ${name}`,
  dismiss: "Kapat",
};
