import type { MessageCatalog } from "../../types";

// Turkish catalog mirror of ../en/lock.ts.

/** "12 saniye", "1 dakika 20 saniye"; bir dakika ya da daha uzun bekleme ikisini de söyler. */
function wait(minutes: number, seconds: number): string {
  if (minutes === 0) return `${seconds} saniye`;
  return seconds === 0 ? `${minutes} dakika` : `${minutes} dakika ${seconds} saniye`;
}

const STRENGTH = { weak: "Zayıf", fair: "Orta", good: "İyi", strong: "Güçlü" } as const;

/** The panic and deadhand triggers (test round 1, T44), as a sentence names them. */
const TRIGGER_NAMES = {
  panic: "panik kısayolu",
  duress: "baskı parolası",
  inactivity: "hareketsizlik silmesi",
} as const;

/** "a", "a ve b", "a, b ve c" (the Turkish "and"). */
function nameList(names: readonly string[]): string {
  if (names.length <= 1) return names.join("");
  return `${names.slice(0, -1).join(", ")} ve ${names[names.length - 1]}`;
}

export const lockMessages: MessageCatalog["lock"] = {
  lockedTitle: "Yappers kilitli",
  startupTitle: "Tekrar hoş geldin",
  lockedLead: "Kilidi açmak için parolanı gir. Yappers arka planda çalışmaya devam eder.",
  startupLead: "Yappers'ı başlatmak için parolanı gir. Sen girene kadar hiçbir şey bağlanmaz.",
  unnamedAccount: "Hesabın",
  passwordLabel: "Parola",
  unlock: "Kilidi aç",
  capsLock: "Caps Lock açık",
  waitOver: "Şimdi tekrar deneyebilirsin.",
  unreadableTitle: "Yappers uygulama kilidini denetleyemedi",
  unreadableLead: "Denetleyene kadar hiçbir şey gösterilmez. Verilerin değişmedi.",

  refusal: (code: string): string => {
    switch (code) {
      case "app_password_wrong":
        return "Bu parola doğru değil.";
      case "app_password_throttled":
        return "Çok fazla yanlış parola girildi.";
      case "app_password_current_required":
        return "Şu anki parolanı gir.";
      case "app_password_empty":
        return "Bir parola gir.";
      case "app_password_too_long":
        return "Bu parola çok uzun. En fazla 1.024 bayt (yaklaşık 1.000 karakter) kullan.";
      case "app_locked":
        return "Yappers bu sırada kilitlendi. Kilidini aç, sonra tekrar dene.";
      case "app_password_not_set":
        return "Bu cihazda uygulama parolası ayarlanmamış.";
      case "app_password_no_account":
        return "Bu cihazda henüz bir hesap yok.";
      case "app_password_keystore_unavailable":
        return "Bu bilgisayarın güvenli depolaması şu anda kullanılamıyor. Hiçbir şey değişmedi.";
      case "app_password_keystore_failed":
        return "Bu bilgisayarın güvenli depolaması değişikliği reddetti. Hiçbir şey değişmedi.";
      case "app_password_conflict":
        return "Sen işlem yaparken bu cihazın anahtarları değişti. Hiçbir şey değişmedi; tekrar dene.";
      case "app_password_restore_pending":
        return "Hesabın hâlâ geri yükleniyor. Bitince tekrar dene.";
      case "app_password_same_as_duress":
        return "Bu parola Yappers'da başka bir amaç için zaten kullanılıyor. Farklı bir parola seç.";
      case "backend_unavailable":
        return "Yappers'ın hizmeti yanıt vermiyor. Biraz sonra tekrar dene.";
      default:
        return "Yappers bunu yapamadı. Hiçbir şey değişmedi.";
    }
  },
  retryIn: (minutes: number, seconds: number) => `${wait(minutes, seconds)} sonra tekrar dene.`,

  lockNow: "Yappers'ı kilitle",
  lockFailed: "Yappers kilitlenemedi. Tekrar dene.",

  incomingCall: "Gelen arama",
  answerNeedsPassword: "Yanıtlamak için parolanı gir.",
  accept: "Kabul et",
  decline: "Reddet",
  inCall: "Görüşmede",
  mute: "Sesini kapat",
  unmute: "Sesini aç",
  hangUp: "Kapat",
  callEnded: "Sen yanıtlamadan arama sona erdi.",

  fields: {
    currentLabel: "Şu anki parola",
    newLabel: "Yeni parola",
    repeatLabel: "Parolayı tekrar gir",
    showPassword: "Parolayı göster",
    mismatch: "İki parola aynı değil.",
    same: "Şu anki parolandan farklı bir parola seç.",
    strengthTitle: "Parola gücü",
    strengthLabel: (level) => `Parola gücü: ${STRENGTH[level]}`,
    strengthHint: (level) => {
      switch (level) {
        case "weak":
          return "Zayıf. En az 12 karakter kullan; birbiriyle ilgisiz birkaç kelime iyi iş görür.";
        case "fair":
          return "Orta. Daha uzun bir parola ya da bir kelime daha, tahmin etmeyi çok zorlaştırır.";
        case "good":
          return "İyi.";
        case "strong":
          return "Güçlü.";
      }
    },
    forgotTitle: "Sıfırlama yok",
    forgot:
      "Bu parolayı unutursan bu cihazın anahtarlarına dönmenin tek yolu hesabını kurtarma kelimelerinden geri yüklemektir. Yappers parolayı sıfırlayamaz.",
    deviceOnly:
      "Bu parola yalnızca bu cihazı korur. Diğer cihazlarının kendi parolası vardır.",
  },

  settings: {
    groupTitle: "Uygulama parolası",
    groupDescriptionOffMobile: "Yappers başlarken parola iste. Bu cihazı kilitlemek için Şimdi kilitle'yi kullan.",
    groupDescriptionOnMobile: "Yappers başlarken parolayı ister. İstediğin zaman Şimdi kilitle'yi kullanabilirsin.",
    protectsMobile: "Kilit, bu cihazı kullanan diğer kişileri Yappers'dan uzak tutar. Yeniden başlattıktan sonra parolayı girene kadar cihaz anahtarları mühürlü kalır. Ele geçirilmiş bir cihazı korumaz.",
    removeDescriptionMobile: "Yappers artık parola istemez. Bu cihazın anahtarları cihazın güvenli depolamasına döner.",
    removeConfirmDescriptionMobile: "Yappers başlarken ya da kilitlenirken artık parola istemez. Bu cihazı kullanan herkes Yappers'ı açabilir. Daha sonra yeni bir parola belirleyebilirsin.",
    idleDescriptionMobile: "Yappers'da bu kadar süre etkileşim olmazsa kilitle. Bu cihazda saklanır.",
    groupDescriptionOff:
      "Yappers başlarken parola iste ve Yappers'ı kilit düğmesiyle ya da Ctrl+L ile kilitle.",
    groupDescriptionOn:
      "Yappers başlarken parolayı ister. İstediğin zaman kilit düğmesiyle ya da Ctrl+L ile kilitleyebilirsin.",
    protects:
      "Kilit, bilgisayarının başındaki kişileri Yappers'dan uzak tutar ve parola girilene kadar bu cihazın anahtarlarını mühürlü tutar. Bu bilgisayarın hesabında oturum açıp doğru araçlara sahip birini durdurmaz.",
    setAction: "Parola belirle",
    setDone: "Uygulama parolası belirlendi. Yappers başlarken parolayı ister.",
    changeTitle: "Parolayı değiştir",
    changeAction: "Parolayı değiştir",
    changeDone: "Parola değiştirildi.",
    removeTitle: "Parolayı kaldır",
    removeDescription:
      "Yappers artık parola istemez. Bu cihazın anahtarları bu bilgisayarın güvenli depolamasına döner.",
    removeAction: "Parolayı kaldır",
    removeDone: "Uygulama parolası kaldırıldı.",
    removeConfirmTitle: "Uygulama parolası kaldırılsın mı?",
    removeConfirmDescription:
      "Yappers başlarken ya da kilitlenirken artık parola istemez ve bu bilgisayarı kullanan herkes Yappers'ı açabilir. İstediğin zaman yeni bir parola belirleyebilirsin.",
    removeConfirmAction: "Parolayı kaldır",
    removeConfirmDeadhand: (triggers: readonly ("panic" | "duress" | "inactivity")[]): string =>
      `Bunlar da kapanır: ${nameList(triggers.map((trigger) => TRIGGER_NAMES[trigger]))}. Hepsi parola ister.`,
    removeChanged: "Sen karar verirken uygulama parolası değişti. Hiçbir şey kaldırılmadı.",
    staleForm: "Uygulama parolası bu arada değişti. Hiçbir şey değişmedi.",
    lockNowAction: "Şimdi kilitle",
    idleLabel: "Kendiliğinden kilitle",
    idleDescription:
      "Yappers'da bu kadar süre fare ya da klavye kullanılmazsa. Bu cihazda saklanır.",
    idleOption: (minutes: number): string => {
      if (minutes === 0) return "Asla";
      if (minutes === 60) return "1 saat sonra";
      return `${minutes} dakika sonra`;
    },
    idleSaveFailed: "Bu seçim kaydedilemedi. Yappers yeniden başlayana kadar geçerli.",
  },

  onboarding: {
    title: "Bu uygulamayı bir parolayla koru",
    lead: "İsteğe bağlı. Yappers başlarken ve sen kilitlediğinde parolayı ister; sen girene kadar bu cihazın anahtarlarını mühürlü tutar.",
    laterNote: "Sonra Ayarlar > Gizlilik'ten belirleyebilir, değiştirebilir ya da kaldırabilirsin.",
    skip: "Şimdilik geç",
    emptyHint: "Bir parola gir ya da Şimdilik geç'i seç.",
  },
};
