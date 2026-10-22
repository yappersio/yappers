import { commandErrorMessage } from "../../commandErrors";
import type { MessageCatalog } from "../../types";

// Turkish catalog mirror of ../en/deadhand.ts.

type TriggerName = "panic" | "duress" | "inactivity";

/** The trigger's name as a subject ("Panik kısayolu") and as an object ("panik kısayolunu"). */
const SUBJECT = {
  panic: "Panik kısayolu",
  duress: "Baskı parolası",
  inactivity: "Otomatik silme",
} as const;

const OBJECT = {
  panic: "panik kısayolunu",
  duress: "baskı parolasını",
  inactivity: "otomatik silmeyi",
} as const;

const capitalized = (text: string): string => `${text[0]?.toLocaleUpperCase("tr-TR") ?? ""}${text.slice(1)}`;

export const deadhandMessages: MessageCatalog["deadhand"] = {
  settings: {
    groupTitle: "Acil silme",
    groupDescription:
      "Yappers'ı açmadan bu cihazdaki her şeyi sil: bir kısayolla, ikinci bir parolayla ya da uzun süre açılmazsa. Hepsi uygulama parolası ister.",
    mobileGroupDescription:
      "Bu cihazdaki her şeyi sil: ikinci bir parolayla ya da uzun süre açılmazsa. Hepsi uygulama parolası ister.",
    unreadableTitle: "Bu ayarlar okunamadı",
    unreadable: "Hiçbir şey değişmedi. Birazdan tekrar dene.",
    needsPasswordTitle: "Önce uygulama parolası belirle",
    needsPassword:
      "Bunlar uygulama parolası ister (yukarıda). Parolayı kaldırırsan hepsi kapanır.",
    needsPasswordFor: {
      panic: "Önce bir uygulama parolası belirle. Panik kısayolu yalnızca onunla çalışır.",
      duress: "Önce bir uygulama parolası belirle. Baskı parolası yalnızca onunla çalışır.",
      inactivity: "Önce bir uygulama parolası belirle. Uzun süre açılmazsa silme yalnızca onunla çalışır.",
    },
    setPassword: "Parola belirle",
    wipeTitle: "Silme geri alınamaz",
    wipe: "Hesap anahtarların, mesajların, dosyaların ve ayarların bu cihazdan silinir; Yappers yeni kurulmuş gibi açılır. Diğer cihazların bundan haberdar olmaz: sonra birinden bu cihazı kaldır. Hesabını yalnızca kurtarma kelimelerin ya da başka bir cihazın geri getirir.",
    diskNote:
      "Yappers'ın dosyaları diskte şifreli değil; SSD'de silinen veriler, disk o alanı yeniden kullanana kadar özel araçlarla okunabilir. Bu ayarlar yalnızca bu cihaz için.",

    panicTitle: "Panik kısayolu",
    panicDescription:
      "Yappers arka plandayken bile her yerde bir tuş bileşimine bas. Yappers uygulama parolanı ister; doğruysa bu cihazdaki her şeyi siler.",
    panicSwitch: "Bu cihazı bir kısayolla sil",
    shortcutLabel: "Kısayol",
    shortcutChange: "Kısayolu değiştir",
    shortcutWorks: "Her uygulamada çalışır.",
    shortcutUnavailable:
      "Bu kısayol alınamadı, şu an çalışmıyor. Başka bir uygulama kullanıyor olabilir: başkasını seç.",
    shortcutStarting: "Kısayol hazırlanıyor…",

    duressTitle: "Baskı parolası",
    duressDescription:
      "İkinci bir parola. Uygulama parolası istendiğinde (açılışta ya da kilit ekranında) bunu girersen bu cihaz sessizce silinir ve Yappers sıfırdan kurulmuş gibi açılır. Dışarıdan bakan biri farkı anlayamaz.",
    duressSwitch: "Bu cihazı ikinci bir parolayla sil",
    duressLabel: "Baskı parolası",
    duressIsSet: "Belirlendi. Bir daha gösterilmez.",
    duressChange: "Baskı parolasını değiştir",

    inactivityTitle: "Uzun süre açılmazsa sil",
    inactivityDescription:
      "Yappers'ın kilidi bu süre boyunca açılmazsa bu cihazdaki her şey silinir: bir sonraki açılışta, hiçbir şey sormadan önce ya da Yappers kilitli dururken.",
    inactivitySwitch: "Uzun süre kullanılmazsa bu cihazı sil",
    inactivityLabel: "Şu süre sonra sil",
    inactivityChange: "Süreyi değiştir",
    inactivityOption: (count: number): string => `${count} gün`,
    inactivityDue: (when: string): string =>
      `O zamana kadar kilidi açmazsan ${when} tarihinde silinir.`,
    inactivityClock:
      "Süre, kilidin son açıldığı andan sayılır. Cihazın saatini geri almak bunu bozabilir.",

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
          return "Silmeyi başlatacak tuşları seç. Basınca uygulama parolan istenir; doğruysa bu cihazdaki her şey silinir.";
        case "duress":
          return "İkinci bir parola seç. Uygulama parolası istendiğinde bunu girersen bu cihaz sessizce silinir.";
        case "inactivity":
          return "Kilit ne kadar süre açılmazsa bu cihaz silinsin, seç.";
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
      "Ctrl, Alt ya da Win ekle ki yazarken yanlışlıkla basılmasın. Tek başına Shift yetmez.",
    shortcutNeedsModifier: "Bu tuşa Ctrl, Alt ya da Win ekle.",
    shortcutRecord: "Kısayol seç",
    shortcutRecording: "Tuşlara bas… (Esc iptal eder)",
    proofTitle: "Kurtarma kelimelerini sakladığını göster",
    proofWordsLead:
      "Silmeden sonra hesabına yalnızca kurtarma kelimelerinle ya da başka bir cihazınla dönebilirsin. Şu kelimeleri gir.",
    proofWord: (position: number): string => `${position}. kelime`,
    showWord: "Kelimeyi göster",
    proofUseDevice: "Onun yerine başka bir cihaz kullan",
    proofUseWords: "Onun yerine kurtarma kelimelerini gir",
    proofDeviceLead:
      "Hesabının başka bir cihazda kurulu olduğuna bakılır. Silmeden sonra o cihazla eşleştirip hesabını geri getirebilirsin.",
    proofNoWordsLead:
      "Bu cihazda kurtarma kelimelerin yok; hesabının başka bir cihazda kurulu olduğuna bakılır. Silmeden sonra o cihazla eşleştirip hesabını geri getirebilirsin.",
  },

  confirm: {
    title: (trigger: TriggerName, mode: "on" | "change" | "off"): string =>
      mode === "on" ? `${SUBJECT[trigger]} açılsın mı?` : `${SUBJECT[trigger]} kapatılsın mı?`,
    description: (trigger: TriggerName, mode: "on" | "change" | "off"): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Baskı parolası unutulur ve yanlış parola sayılır. İstediğin zaman yenisini belirleyebilirsin."
          : `${capitalized(SUBJECT[trigger])} kapanır. Bu cihazdaki hiçbir şey silinmez. İstediğin zaman tekrar açabilirsin.`;
      }
      switch (trigger) {
        case "panic":
          return "Bundan sonra kısayola basıp uygulama parolanı girersen bu cihazdaki hesap anahtarların, mesajların, dosyaların ve ayarların silinir; süren arama ya da aktarım kesilir. Geri alınamaz.";
        case "duress":
          return "Bundan sonra uygulama parolası istendiğinde baskı parolasını girersen bu cihazdaki hesap anahtarların, mesajların, dosyaların ve ayarların sessizce silinir. Geri alınamaz.";
        case "inactivity":
          return "Bundan sonra kilit seçtiğin süre boyunca açılmazsa bu cihazdaki hesap anahtarların, mesajların, dosyaların ve ayarların silinir. Geri alınamaz.";
      }
    },
    action: (mode: "on" | "change" | "off"): string => (mode === "on" ? "Aç" : "Kapat"),
    changed: "Bu arada ayarlar değişti. Hiçbir şey değişmedi.",
  },

  panic: {
    title: "Bu cihazdaki veriler silinsin mi?",
    lead: "Bu cihazdaki hesap anahtarları, mesajlar, dosyalar ve ayarlar silinir ve Yappers yeni kurulmuş gibi açılır. Süren arama ya da aktarım kesilir. Geri alınamaz. Devam etmek için uygulama parolanı gir.",
    passwordLabel: "Uygulama parolası",
    wipe: "Bu cihazdaki verileri sil",
    cancel: "Vazgeç",
    wiping: "Bu cihaz siliniyor. Yappers birazdan yeniden açılır.",
    turnedOff: "Panik kısayolu kapatıldı. Hiçbir şey silinmedi.",
    shortcutFailed: (keys: string): string =>
      `${keys} panik kısayolu alınamadı. Başka bir uygulama kullanıyor olabilir.`,
  },

  problem: (problem: string): string => {
    switch (problem) {
      case "password_empty":
        return "Uygulama parolanı gir.";
      case "password_too_long":
        return "Parola çok uzun. En fazla 1.024 bayt (yaklaşık 1.000 karakter) olabilir.";
      case "duress_empty":
        return "Baskı parolasını gir.";
      case "duress_too_long":
        return "Parola çok uzun. En fazla 1.024 bayt (yaklaşık 1.000 karakter) olabilir.";
      case "duress_mismatch":
        return "İki baskı parolası aynı değil.";
      case "shortcut_missing":
        return "Önce bir kısayol seç.";
      case "shortcut_unchanged":
        return "Panik kısayolu zaten bu.";
      case "shortcut_voice":
        return "Bu tuş bileşimi bas-konuş için kullanılıyor. Başkasını seç.";
      case "shortcut_unavailable":
        return "Bu kısayol alınamadı. Başka bir uygulama kullanıyor olabilir: başkasını seç.";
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
