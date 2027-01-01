import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";

// Turkish catalog mirror of ../en/deadhand.ts.

type TriggerName = "panic" | "duress" | "inactivity";

/** The trigger's name as a subject ("Panik kısayolu") and as an object ("panik kısayolunu"). */
const SUBJECT = {
  panic: "Panik kısayolu",
  duress: "Baskı parolası",
  inactivity: "Uzun süre açılmazsa silme",
} as const;

const OBJECT = {
  panic: "panik kısayolunu",
  duress: "baskı parolasını",
  inactivity: "uzun süre açılmazsa silmeyi",
} as const;

const capitalized = (text: string): string => `${text[0]?.toLocaleUpperCase("tr-TR") ?? ""}${text.slice(1)}`;

export const deadhandMessages: MessageCatalog["deadhand"] = {
  settings: {
    groupTitle: "Acil silme",
    groupDescription:
      "Bu cihazdaki Yappers verilerini hızla sil: kısayolla, ikinci parolayla ya da uzun süre açılmazsa sil.",
    mobileGroupDescription:
      "Bu cihazdaki Yappers verilerini sil: ikinci parolayla ya da uzun süre açılmazsa sil.",
    unreadableTitle: "Bu ayarlar okunamadı",
    unreadable: "Hiçbir şey değişmedi. Birazdan tekrar dene.",
    needsPasswordTitle: "Önce uygulama parolası belirle",
    needsPassword:
      "Bunlar uygulama parolası ister. Parolayı kaldırırsan hepsi kapanır.",
    needsPasswordFor: {
      panic: "Önce bir uygulama parolası belirle. Panik kısayolu yalnızca onunla çalışır.",
      duress: "Önce bir uygulama parolası belirle. Baskı parolası yalnızca onunla çalışır.",
      inactivity: "Önce bir uygulama parolası belirle. Uzun süre açılmazsa silme yalnızca onunla çalışır.",
    },
    setPassword: "Uygulama parolası belirle",
    wipeTitle: "Silme geri alınamaz",
    wipe: "Bu cihazdaki tüm Yappers verileri silinir. Başkalarındaki kopyalar kalır, diğer cihazlarına haber verilmez. Hesabı yalnızca kurtarma kelimelerin ya da başka bir cihaz geri getirir.",
    diskNote:
      "Diskte şifreli değil; SSD'de silinen verinin izi kalabilir.",

    panicTitle: "Panik kısayolu",
    panicDescription:
      "Her yerde kısayola bas ve parolanı gir; bu cihazdaki Yappers verileri silinir.",
    shortcutLabel: "Kısayol",
    shortcutChange: "Kısayolu değiştir",
    shortcutWorks: "Her uygulamada çalışır.",
    shortcutUnavailable:
      "Bu kısayol çalışmıyor; başka bir uygulama kullanıyor olabilir. Başkasını seç.",
    shortcutStarting: "Kısayol hazırlanıyor…",

    duressTitle: "Baskı parolası",
    duressDescription:
      "İkinci bir parola. Kilit açarken girilirse bu cihazdaki Yappers verilerini sessizce siler.",
    duressIsSet: "Belirlendi",
    duressHidden: "Bir daha gösterilmez.",
    duressChange: "Parolayı değiştir",

    inactivityTitle: "Uzun süre açılmazsa sil",
    inactivityDescription:
      "Bu süre boyunca bu cihazda hiçbir hesap kullanmazsan bu hesabın cihazdaki verileri silinir.",
    inactivityLabel: "Şu süre sonra sil",
    inactivityChange: "Süreyi değiştir",
    inactivityOption: (count: number): string => `${count} gün`,
    inactivityDue: (when: string): string =>
      `Bu hesabın cihazdaki verilerini korumak için ${when} öncesinde burada herhangi bir hesabı kullan.`,
    inactivityClock:
      "Bu cihazda en son kullandığın hesap esas alınır. Saati geri almak silmeyi engelleyebilir.",

    done: (trigger: TriggerName, mode: "on" | "change" | "off"): string => {
      switch (mode) {
        case "on":
          return `${SUBJECT[trigger]} açıldı.`;
        case "change":
          return `${SUBJECT[trigger]} değiştirildi.`;
        case "off":
          return `${SUBJECT[trigger]} kapatıldı.`;
      }
    },
  },

  dialog: {
    title: (trigger: TriggerName, mode: "on" | "change" | "off"): string => {
      switch (mode) {
        case "on":
          return `${capitalized(OBJECT[trigger])} aç`;
        case "change":
          return trigger === "inactivity"
            ? "Silme süresini değiştir"
            : `${capitalized(OBJECT[trigger])} değiştir`;
        case "off":
          return `${capitalized(OBJECT[trigger])} kapat`;
      }
    },
    lead: (trigger: TriggerName, mode: "on" | "change" | "off"): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Baskı parolası unutulur. Bundan sonra o parola yanlış parola sayılır."
          : `${capitalized(SUBJECT[trigger])} kapanır. Bu cihazdaki hiçbir şey silinmez.`;
      }
      switch (trigger) {
        case "panic":
          return "Silmeyi başlatacak tuşları seç.";
        case "duress":
          return "Bu cihazdaki Yappers verilerini sessizce silecek ikinci bir parola seç.";
        case "inactivity":
          return "Bu cihazda hiçbir hesap kullanmadığında bu hesabın yerel verilerinin ne zaman silineceğini seç.";
      }
    },
    submit: (mode: "on" | "change" | "off"): string => {
      switch (mode) {
        case "on":
          return "Aç";
        case "change":
          return "Kaydet";
        case "off":
          return "Kapat";
      }
    },
    appPasswordLabel: "Uygulama parolası",
    appPasswordHint: "Bu değişikliği onaylar.",
    duressLabel: "Baskı parolası",
    duressRepeatLabel: "Baskı parolasını tekrar gir",
    showPassword: "Parolayı göster",
    periodLabel: "Şu süre sonra sil",
    shortcutLabel: "Kısayol",
    shortcutHint:
      "Yazarken tetiklenmesin diye Ctrl, Alt ya da Win ekle.",
    shortcutNeedsModifier: "Bu tuşa Ctrl, Alt ya da Win ekle.",
    shortcutRecord: "Kısayol seç",
    shortcutRecording: "Tuşlara bas… (Esc iptal eder)",
    proofTitle: "Kelimelerini doğrula",
    proofWordsLead:
      "Silmeden sonra bu kelimeler gerekir. İstenenleri gir.",
    proofWord: (position: number): string => `${position}. kelime`,
    showWord: "Kelimeyi göster",
    proofUseDevice: "Başka cihaz kullan",
    proofUseWords: "Kelimeleri gir",
    proofDeviceLead:
      "Geri dönmek için başka bir cihazın olmalı; bu kontrol edilir.",
    proofNoWordsLead:
      "Kurtarma kelimelerin bu cihazda yok; geri dönmek için başka bir cihaz gerekir.",
  },

  confirm: {
    title: (trigger: TriggerName, mode: "on" | "change" | "off"): string =>
      mode === "on" ? `${SUBJECT[trigger]} açılsın mı?` : `${SUBJECT[trigger]} kapatılsın mı?`,
    description: (trigger: TriggerName, mode: "on" | "change" | "off"): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Bundan sonra yanlış parola sayılır."
          : "Bu cihazdaki hiçbir şey silinmez.";
      }
      switch (trigger) {
        case "panic":
          return "Kısayol ve uygulama parolan bu cihazdaki Yappers verilerini siler. Geri alınamaz.";
        case "duress":
          return "Kilit açarken girilirse bu cihazdaki Yappers verileri sessizce silinir. Geri alınamaz.";
        case "inactivity":
          return "Zamanında burada herhangi bir hesap kullanmazsan bu hesabın cihazdaki verileri kalıcı olarak silinir.";
      }
    },
    action: (mode: "on" | "change" | "off"): string => (mode === "on" ? "Aç" : "Kapat"),
    changed: "Bu arada ayarlar değişti. Hiçbir şey değişmedi.",
  },

  panic: {
    title: "Bu cihazdaki Yappers verileri silinsin mi?",
    lead: "Yappers'ın burada tuttuğu her şey silinir. Geri alınamaz.",
    passwordLabel: "Uygulama parolası",
    wipe: "Verileri sil",
    cancel: "Vazgeç",
    wiping: "Bu cihazdaki Yappers verileri siliniyor. Yappers birazdan yeniden açılır.",
    turnedOff: "Panik kısayolu kapatıldı. Hiçbir şey silinmedi.",
    shortcutFailed: (keys: string): string =>
      `${keys} panik kısayolu alınamadı. Başka bir uygulama kullanıyor olabilir.`,
  },

  problem: (problem: string): string => {
    switch (problem) {
      case "password_empty":
        return "Uygulama parolanı gir.";
      case "password_too_long":
        return "Çok uzun. En fazla yaklaşık 1.000 karakter olabilir.";
      case "duress_empty":
        return "Baskı parolasını gir.";
      case "duress_too_long":
        return "Çok uzun. En fazla yaklaşık 1.000 karakter olabilir.";
      case "duress_mismatch":
        return "İki baskı parolası aynı değil.";
      case "shortcut_missing":
        return "Önce bir kısayol seç.";
      case "shortcut_unchanged":
        return "Panik kısayolu zaten bu.";
      case "shortcut_voice":
        return "Bu tuş bileşimi bas-konuş için kullanılıyor. Başkasını seç.";
      case "shortcut_unavailable":
        return "Bu kısayol kullanılamıyor. Başkasını seç.";
      case "period_unchanged":
        return "Süre zaten bu.";
      case "proof_incomplete":
        return "Üç kelimeyi de gir.";
      case "locked":
        return "Yappers kilitli. Kilidi açıp tekrar dene.";
      case "stale":
        return "Bu arada ayarlar değişti. Hiçbir şey değişmedi.";
      default:
        return "Yapılamadı. Hiçbir şey değişmedi.";
    }
  },

  refusal: (code: string): string => commandErrorMessage("tr", code, "deadhand.refusal"),
};
