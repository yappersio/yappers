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
  inactivity: "uzun süre açılmazsa silme",
} as const;

/** "a", "a ve b", "a, b ve c" (the Turkish "and"). */
function nameList(names: readonly string[]): string {
  if (names.length <= 1) return names.join("");
  return `${names.slice(0, -1).join(", ")} ve ${names[names.length - 1]}`;
}

export const lockMessages: MessageCatalog["lock"] = {
  lockedTitle: "Yappers kilitli",
  startupTitle: "Tekrar hoş geldin",
  backgroundChange: "Kilit arka planını değiştir",
  unnamedAccount: "Hesabın",
  passwordLabel: "Parola",
  unlock: "Kilidi aç",
  // Kilitliyken kimliğin altında içeriksiz bilgiler (#171).
  ambient: {
    active: "Yappers çalışıyor",
    mirroring: (count: number) =>
      count === 1 ? "1 Space yansıtılıyor" : `${count} Space yansıtılıyor`,
    holdingBackups: (count: number) =>
      count === 1 ? "1 arkadaşın yedeği tutuluyor" : `${count} arkadaşın yedeği tutuluyor`,
    standardMode: "Standart bağlantı",
    privateMode: "Gizli bağlantı",
  },
  capsLock: "Caps Lock açık",
  waitOver: "Şimdi tekrar deneyebilirsin.",
  unreadableTitle: "Kilit kontrol edilemedi",
  unreadableLead: "Kontrol edilene kadar hiçbir şey gösterilmez. Verilerin değişmedi.",

  refusal: (code: string): string => commandErrorMessage("tr", code, "lock.refusal"),
  retryIn: (minutes: number, seconds: number) => `${wait(minutes, seconds)} sonra tekrar dene.`,

  lockNow: "Yappers'ı kilitle",
  lockFailed: "Yappers kilitlenemedi. Tekrar dene.",
  liveConfirm: {
    title: "Yappers kilitlensin mi?",
    description: (stream: "screen" | "camera", inCall: boolean): string =>
      `${stream === "camera" ? "Kilitlemek kameranı kapatır." : "Kilitlemek yayınını bitirir."}${
        inCall ? " Görüşmen kilidin arkasında sürer." : ""}`,
    action: "Kilitle",
  },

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
          return "Orta. Bir kelime daha eklersen güçlenir.";
        case "good":
          return "İyi.";
        case "strong":
          return "Güçlü.";
      }
    },
    forgotTitle: "Sıfırlama yok",
    forgot:
      "Unutursan kurtarma kelimelerin gerekir. Yappers sıfırlayamaz.",
    deviceOnly:
      "Yalnızca bu cihazı korur.",
  },

  settings: {
    groupTitle: "Uygulama parolası",
    groupDescriptionOffMobile: "Yappers açılırken parola sorsun.",
    groupDescriptionOnMobile: "Yappers açılırken parola sorar.",
    protectsMobile: "Cihazını kullanan başkalarını dışarıda tutar. Ele geçirilmiş cihazı korumaz.",
    removeDescriptionMobile: "Yappers artık parola sormaz.",
    removeConfirmDescriptionMobile: "Cihazını kullanan herkes Yappers'ı açabilir.",
    idleDescriptionMobile: "Bu süre kullanılmazsa kilitlenir; görüşme ya da yayın sırasında kilitlenmez.",
    groupDescriptionOff:
      "Açılışta parola sorsun. İstediğinde Ctrl+L ile kilitle.",
    groupDescriptionOn:
      "Açılışta parola sorar. İstediğin zaman Ctrl+L ile kilitle.",
    protects:
      "Bilgisayarına oturan birini dışarıda tutar, oturumunu ele geçireni durdurmaz.",
    setAction: "Parola belirle",
    setDone: "Parola belirlendi.",
    changeTitle: "Parolayı değiştir",
    changeAction: "Parolayı değiştir",
    changeDone: "Parola değiştirildi.",
    removeTitle: "Parolayı kaldır",
    removeDescription:
      "Yappers artık parola sormaz.",
    removeAction: "Parolayı kaldır",
    removeDone: "Parola kaldırıldı.",
    removeConfirmTitle: "Parola kaldırılsın mı?",
    removeConfirmDescription:
      "Bilgisayarı kullanan herkes Yappers'ı açabilir.",
    removeConfirmAction: "Parolayı kaldır",
    removeConfirmDeadhand: (triggers: readonly ("panic" | "duress" | "inactivity")[]): string =>
      `Bunlar da kapanır: ${nameList(triggers.map((trigger) => TRIGGER_NAMES[trigger]))}. Hepsi parola ister.`,
    removeChanged: "Bu arada uygulama parolası değişti. Hiçbir şey kaldırılmadı.",
    staleForm: "Uygulama parolası bu arada değişti. Hiçbir şey değişmedi.",
    lockNowAction: "Şimdi kilitle",
    idleLabel: "Otomatik kilitle",
    idleDescription:
      "Bu süre fare ya da klavye kullanılmazsa. Görüşme ya da yayın sırasında kilitlenmez.",
    idleOption: (minutes: number): string => {
      if (minutes === 0) return "Asla";
      if (minutes === 60) return "1 saat sonra";
      return `${minutes} dakika sonra`;
    },
    idleSaveFailed: "Bu seçim kaydedilemedi. Yappers yeniden başlayana kadar geçerli.",
  },

  lockGroup: {
    title: "Kilit",
    askOnOpen: "Açılışta parola sor",
    biometric: "Parmak izi veya yüz kullan",
    callsRequireUnlock: "Gelen aramalarda kilidi sor",
    reauthTitle: "Uygulama parolanı gir",
    reauthAction: "Onayla",
    passwordLabel: "Uygulama parolası",
    needPassword: "Önce “Açılışta parola sor”u aç.",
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
    promptUsePassword: "Parolayı kullan",
    unlockWithBiometric: "Parmak izi kullan",
  },

  onboarding: {
    title: "Yappers'ı parolayla koru",
    lead: "İsteğe bağlı. Yappers açılışta ve kilitlediğinde sorar.",
    laterNote: "Sonra Ayarlar > Gizlilik'ten belirleyebilir, değiştirebilir ya da kaldırabilirsin.",
    skip: "Şimdilik geç",
    emptyHint: "Bir parola gir ya da “Şimdilik geç”e bas.",
  },
};
