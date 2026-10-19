import { commandErrorMessage } from "../../commandErrors";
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
  inactivity: "otomatik silme",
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
  startupLead: "Yappers'ı başlatmak için parolanı gir. Girene kadar hiçbir şey bağlanmaz.",
  unnamedAccount: "Hesabın",
  passwordLabel: "Parola",
  unlock: "Kilidi aç",
  capsLock: "Caps Lock açık",
  waitOver: "Şimdi tekrar deneyebilirsin.",
  unreadableTitle: "Uygulama kilidi kontrol edilemedi",
  unreadableLead: "Kontrol edilene kadar hiçbir şey gösterilmez. Verilerin değişmedi.",

  refusal: (code: string): string => commandErrorMessage("tr", code, "lock.refusal"),
  retryIn: (minutes: number, seconds: number) => `${wait(minutes, seconds)} sonra tekrar dene.`,

  lockNow: "Yappers'ı kilitle",
  lockFailed: "Yappers kilitlenemedi. Tekrar dene.",

  incomingCall: "Gelen arama",
  answerNeedsPassword: "Yanıtlamak için parolanı gir.",
  accept: "Kabul et",
  decline: "Reddet",
  inCall: "Aramada",
  mute: "Mikrofonu kapat",
  unmute: "Mikrofonu aç",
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
      "Bu parolayı unutursan tek yol hesabını kurtarma kelimelerinle geri yüklemek. Yappers parolayı sıfırlayamaz.",
    deviceOnly:
      "Bu parola yalnızca bu cihaz için. Diğer cihazlarının kendi parolası olur.",
  },

  settings: {
    groupTitle: "Uygulama parolası",
    groupDescriptionOffMobile: "Yappers açılırken parola sorsun. Kilitlemek için “Şimdi kilitle”yi kullan.",
    groupDescriptionOnMobile: "Yappers açılırken parola sorar. İstediğin zaman “Şimdi kilitle”ye basabilirsin.",
    protectsMobile: "Kilit, cihazını kullanan başkalarını Yappers'tan uzak tutar. Parolayı girene kadar anahtarlar kilitli kalır. Ele geçirilmiş bir cihazı korumaz.",
    removeDescriptionMobile: "Yappers artık parola sormaz. Anahtarlar cihazın güvenli deposunda kalır.",
    removeConfirmDescriptionMobile: "Yappers açılırken ya da kilitlenince artık parola sormaz. Cihazını kullanan herkes Yappers'ı açabilir. Sonra yeni parola belirleyebilirsin.",
    idleDescriptionMobile: "Bu süre boyunca Yappers kullanılmazsa kilitlenir. Bu cihazda saklanır.",
    groupDescriptionOff:
      "Yappers açılırken parola sorsun; kilit düğmesiyle ya da Ctrl+L ile kilitle.",
    groupDescriptionOn:
      "Yappers açılırken parola sorar. İstediğin zaman kilit düğmesi ya da Ctrl+L ile kilitleyebilirsin.",
    protects:
      "Kilit, bilgisayarının başına geçen birini Yappers'tan uzak tutar; parola girilene kadar anahtarlar kilitli kalır. Bilgisayarında oturum açabilen ve doğru araçları olan birini durdurmaz.",
    setAction: "Parola belirle",
    setDone: "Uygulama parolası belirlendi. Yappers açılırken parola sorar.",
    changeTitle: "Parolayı değiştir",
    changeAction: "Parolayı değiştir",
    changeDone: "Parola değiştirildi.",
    removeTitle: "Parolayı kaldır",
    removeDescription:
      "Yappers artık parola sormaz. Anahtarlar bilgisayarın güvenli deposunda kalır.",
    removeAction: "Parolayı kaldır",
    removeDone: "Uygulama parolası kaldırıldı.",
    removeConfirmTitle: "Uygulama parolası kaldırılsın mı?",
    removeConfirmDescription:
      "Yappers açılırken ya da kilitlenince artık parola sormaz; bilgisayarı kullanan herkes Yappers'ı açabilir. İstediğin zaman yeni parola belirleyebilirsin.",
    removeConfirmAction: "Parolayı kaldır",
    removeConfirmDeadhand: (triggers: readonly ("panic" | "duress" | "inactivity")[]): string =>
      `Bunlar da kapanır: ${nameList(triggers.map((trigger) => TRIGGER_NAMES[trigger]))}. Hepsi parola ister.`,
    removeChanged: "Bu arada uygulama parolası değişti. Hiçbir şey kaldırılmadı.",
    staleForm: "Uygulama parolası bu arada değişti. Hiçbir şey değişmedi.",
    lockNowAction: "Şimdi kilitle",
    idleLabel: "Otomatik kilitle",
    idleDescription:
      "Bu süre boyunca fare ya da klavye kullanılmazsa. Bu cihazda saklanır.",
    idleOption: (minutes: number): string => {
      if (minutes === 0) return "Asla";
      if (minutes === 60) return "1 saat sonra";
      return `${minutes} dakika sonra`;
    },
    idleSaveFailed: "Bu seçim kaydedilemedi. Yappers yeniden başlayana kadar geçerli.",
  },

  lockGroup: {
    title: "Kilit",
    askOnOpen: "Açılışta şifre sor",
    biometric: "Parmak izi veya yüz kullan",
    callsRequireUnlock: "Gelen aramalarda kilidi sor",
    reauthTitle: "Uygulama parolanı gir",
    reauthAction: "Onayla",
    passwordLabel: "Uygulama parolası",
    needPassword: "Önce “Açılışta şifre sor”u aç.",
    wrong: "Parola yanlış. Hiçbir şey değişmedi.",
    throttled: "Çok fazla deneme. Biraz sonra tekrar dene.",
    failed: "Bu değiştirilemedi. Tekrar dene.",
    biometricOn: "Parmak iziyle açma açık.",
    biometricOff: "Parmak iziyle açma kapalı.",
    biometricCancelled: "Hiçbir şey değişmedi.",
    biometricChanged: "Telefondaki parmak izleri değişti. Uygulama parolanı gir ve yeniden aç.",
    biometricLockout: "Çok fazla deneme. Uygulama parolanı gir.",
    callsOn: "Aramalar telefonun kilidini sorar.",
    callsOff: "Aramalar kilit ekranında cevaplanabilir.",
    promptTitle: "Yappers'ın kilidini aç",
    promptUsePassword: "Uygulama parolasını kullan",
    unlockWithBiometric: "Parmak izi kullan",
  },

  onboarding: {
    title: "Yappers'ı parolayla koru",
    lead: "İsteğe bağlı. Yappers açılırken ve sen kilitlediğinde parola sorar; girene kadar anahtarlar kilitli kalır.",
    laterNote: "Sonra Ayarlar > Gizlilik'ten belirleyebilir, değiştirebilir ya da kaldırabilirsin.",
    skip: "Şimdilik geç",
    emptyHint: "Bir parola gir ya da “Şimdilik geç”e bas.",
  },
};
