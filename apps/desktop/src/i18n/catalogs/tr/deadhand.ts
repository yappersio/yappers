import type { MessageCatalog } from "../../types";

// Turkish catalog mirror of ../en/deadhand.ts.

type TriggerName = "panic" | "duress" | "inactivity";

/** The trigger's name as a subject ("Panik kısayolu") and as an object ("panik kısayolunu"). */
const SUBJECT = {
  panic: "Panik kısayolu",
  duress: "Baskı parolası",
  inactivity: "Hareketsizlik silmesi",
} as const;

const OBJECT = {
  panic: "panik kısayolunu",
  duress: "baskı parolasını",
  inactivity: "hareketsizlik silmesini",
} as const;

export const deadhandMessages: MessageCatalog["deadhand"] = {
  settings: {
    groupTitle: "Panik ve ölü adam anahtarı",
    groupDescription:
      "Yappers'ı açmadan, Yappers'ın bu cihazda sakladığı her şeyi sil: bir kısayolla, ikinci bir parolayla ya da uzun süre uzak kaldığında. Her tetikleyici uygulama parolanı ister.",
    unreadableTitle: "Yappers bu ayarları okuyamadı",
    unreadable: "Hiçbir şey değişmedi. Biraz sonra tekrar dene.",
    needsPasswordTitle: "Önce bir uygulama parolası belirle",
    needsPassword:
      "Bu tetikleyiciler bir uygulama parolası ister (yukarıda). Parolayı kaldırırsan hepsi kapanır.",
    wipeTitle: "Silme geri alınamaz",
    wipe: "Bu cihazdaki hesap anahtarlarını, mesajları, Space geçmişlerini, dosyaları, önbellekleri, ayarları ve günlükleri siler, süren aramaları ve aktarımları sonlandırır ve Yappers'ı yeni kurulmuş gibi yeniden başlatır. Başkalarında kalan kopyalar durur ve diğer cihazların haberdar edilmez: sonradan bunlardan birinde Ayarlar > Cihazlar'dan bu cihazı kaldır. Sonrasında hesabı yalnızca kurtarma kelimelerin ya da hesabının başka bir cihazı geri getirir.",
    diskNote:
      "Yappers'ın dosyaları diskte şifreli değildir; bu yüzden katı hâl sürücüde silinen veriler, sürücü o alanı yeniden kullanana kadar adli inceleme araçlarıyla okunabilir kalabilir. Bu ayarlar bu cihaza aittir; diğer cihazlarının kendi ayarları vardır.",

    panicTitle: "Panik kısayolu",
    panicDescription:
      "Herhangi bir yerde, Yappers tepsideyken bile bir tuş bileşimine bas. Yappers uygulama parolanı ister ve doğruysa bu cihazdaki her şeyi siler.",
    panicSwitch: "Bu cihazı bir kısayolla sil",
    shortcutLabel: "Kısayol",
    shortcutChange: "Kısayolu değiştir",
    shortcutWorks: "Her uygulamada çalışır.",
    shortcutUnavailable:
      "Yappers bu kısayolu alamadı, bu yüzden şu an hiçbir şey yapmıyor. Başka bir uygulama kullanıyor olabilir: başka bir tane seç.",
    shortcutStarting: "Kısayol hazırlanıyor…",

    duressTitle: "Baskı parolası",
    duressDescription:
      "İkinci bir parola. Yappers'ın uygulama parolanı istediği yerde (açılışta ya da kilit ekranında) girilirse bu cihazı tek söz etmeden siler ve Yappers sıfırdan kurulmuş gibi açılır. Yappers bunu gerçek parolayı denetlediği gibi denetler; ikisini hiçbir şey ayırt ettirmez.",
    duressSwitch: "Bu cihazı ikinci bir parolayla sil",
    duressLabel: "Baskı parolası",
    duressIsSet: "Belirlendi. Yappers onu bir daha göstermez.",
    duressChange: "Baskı parolasını değiştir",

    inactivityTitle: "Uzun süre uzak kalınca sil",
    inactivityDescription:
      "Yappers bu süre boyunca kilidi açılmadan kalırsa bu cihazdaki her şeyi siler: bir sonraki açılışta, herhangi bir şey istemeden önce, ya da tepsideki kilitliyken.",
    inactivitySwitch: "Bu cihazı uzun süre kullanılmayınca sil",
    inactivityLabel: "Şu süre sonra sil",
    inactivityChange: "Süreyi değiştir",
    inactivityOption: (count: number): string => `${count} gün`,
    inactivityDue: (when: string): string =>
      `Yappers'ın kilidini o zamana kadar açmazsan ${when} tarihinde siler.`,
    inactivityClock:
      "Süre, Yappers'ın kilidinin son açıldığı andan sayılır. Bilgisayarın saatini geriye almak bunu etkisiz kılabilir.",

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
          return trigger === "inactivity"
            ? "Hareketsizlik silmesini aç"
            : `${OBJECT[trigger][0]?.toUpperCase()}${OBJECT[trigger].slice(1)} aç`;
        case "change":
          return trigger === "inactivity"
            ? "Hareketsizlik süresini değiştir"
            : `${OBJECT[trigger][0]?.toUpperCase()}${OBJECT[trigger].slice(1)} değiştir`;
        case "off":
          return `${OBJECT[trigger][0]?.toUpperCase()}${OBJECT[trigger].slice(1)} kapat`;
      }
    },
    lead: (trigger: TriggerName, mode: "on" | "change" | "off"): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Yappers baskı parolasını unutur. Bundan sonra o parola yanlış parola sayılır."
          : `Yappers ${OBJECT[trigger]} kullanmayı bırakır. Bu cihazdaki hiçbir şey silinmez.`;
      }
      switch (trigger) {
        case "panic":
          return "Silme istemini açacak tuşları seç. Bunlara basınca uygulama parolan istenir ve doğruysa bu cihazdaki her şey silinir.";
        case "duress":
          return "İkinci bir parola seç. Yappers'ın uygulama parolanı istediği yerde bunu girmek, bu cihazı tek söz etmeden siler.";
        case "inactivity":
          return "Yappers'ın kilidi ne kadar açılmadan kalırsa bu cihazı sileceğini seç.";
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
      "Ctrl, Alt ya da Win ekle; böylece yazı yazmak onu asla tetikleyemez. Tek başına Shift yetmez.",
    shortcutNeedsModifier: "Bu tuşa Ctrl, Alt ya da Win ekle.",
    shortcutRecord: "Kısayol seç",
    shortcutRecording: "Tuşlara bas… (Esc iptal eder)",
    proofTitle: "Kurtarma kelimelerini sakladığını göster",
    proofWordsLead:
      "Silmeden sonra hesabına dönmenin tek yolu kurtarma kelimelerin ya da başka bir cihazın. Kurtarma cümlenden şu kelimeleri gir.",
    proofWord: (position: number): string => `${position}. kelime`,
    showWord: "Kelimeyi göster",
    proofUseDevice: "Bunun yerine başka bir cihaz kullan",
    proofUseWords: "Bunun yerine kurtarma kelimelerini gir",
    proofDeviceLead:
      "Yappers hesabının başka bir cihazının kurulu olduğunu denetler. Silmeden sonra ondan eşleştirerek hesabı geri getirebilirsin.",
    proofNoWordsLead:
      "Bu cihazda kurtarma kelimelerin yok; bu yüzden Yappers hesabının başka bir cihazının kurulu olduğunu denetler. Silmeden sonra ondan eşleştirerek hesabı geri getirebilirsin.",
  },

  confirm: {
    title: (trigger: TriggerName, mode: "on" | "change" | "off"): string =>
      mode === "on" ? `${SUBJECT[trigger]} açılsın mı?` : `${SUBJECT[trigger]} kapatılsın mı?`,
    description: (trigger: TriggerName, mode: "on" | "change" | "off"): string => {
      if (mode === "off") {
        return trigger === "duress"
          ? "Yappers baskı parolasını unutur ve o parola yanlış parola sayılır. İstediğin zaman yenisini belirleyebilirsin."
          : `Yappers ${OBJECT[trigger]} kullanmayı bırakır. Bu cihazdaki hiçbir şey silinmez. İstediğin zaman tekrar açabilirsin.`;
      }
      switch (trigger) {
        case "panic":
          return "Bundan sonra kısayola basıp uygulama parolanı girmek bu cihazı siler: hesap anahtarlarını, mesajlarını, dosyalarını ve ayarlarını. Bu geri alınamaz ve süren arama ya da aktarımı sonlandırır. Hesabı yalnızca kurtarma kelimelerin ya da başka bir cihaz geri getirir.";
        case "duress":
          return "Bundan sonra Yappers'ın uygulama parolanı istediği yerde baskı parolasını girmek bu cihazı tek söz etmeden siler: hesap anahtarlarını, mesajlarını, dosyalarını ve ayarlarını. Bu geri alınamaz. Hesabı yalnızca kurtarma kelimelerin ya da başka bir cihaz geri getirir.";
        case "inactivity":
          return "Bundan sonra Yappers seçilen süre boyunca kilidi açılmadan kalırsa bu cihazı siler: hesap anahtarlarını, mesajlarını, dosyalarını ve ayarlarını. Bu geri alınamaz. Hesabı yalnızca kurtarma kelimelerin ya da başka bir cihaz geri getirir.";
      }
    },
    action: (mode: "on" | "change" | "off"): string => (mode === "on" ? "Aç" : "Kapat"),
    changed: "Sen karar verirken bu ayarlar değişti. Hiçbir şey değişmedi.",
  },

  panic: {
    title: "Bu cihazdaki veriler silinsin mi?",
    lead: "Bu bilgisayardaki hesap anahtarlarını, mesajları, dosyaları ve ayarları siler ve Yappers'ı yeni kurulmuş gibi yeniden başlatır. Süren bir arama ya da dosya aktarımı sona erer. Geri alınamaz. Devam etmek için uygulama parolanı gir.",
    passwordLabel: "Uygulama parolası",
    wipe: "Bu cihazdaki verileri sil",
    cancel: "Vazgeç",
    wiping: "Bu cihaz siliniyor. Yappers birazdan yeniden başlar.",
    turnedOff: "Panik kısayolu kapatıldı. Hiçbir şey silinmedi.",
    shortcutFailed: (keys: string): string =>
      `Yappers ${keys} panik kısayolunu alamadı. Başka bir uygulama kullanıyor olabilir.`,
  },

  problem: (problem: string): string => {
    switch (problem) {
      case "password_empty":
        return "Uygulama parolanı gir.";
      case "password_too_long":
        return "Bu parola çok uzun. En fazla 1.024 bayt (yaklaşık 1.000 karakter) kullan.";
      case "duress_empty":
        return "Baskı parolasını gir.";
      case "duress_too_long":
        return "Bu parola çok uzun. En fazla 1.024 bayt (yaklaşık 1.000 karakter) kullan.";
      case "duress_mismatch":
        return "İki baskı parolası aynı değil.";
      case "shortcut_missing":
        return "Önce bir kısayol seç.";
      case "shortcut_unchanged":
        return "Panik kısayolu zaten bu.";
      case "shortcut_voice":
        return "Bas-konuş zaten bu tuş bileşimini kullanıyor. Başka bir tane seç.";
      case "shortcut_unavailable":
        return "Yappers bu kısayolu alamadı. Başka bir uygulama kullanıyor olabilir: başka bir tane seç.";
      case "period_unchanged":
        return "Süre zaten bu.";
      case "proof_incomplete":
        return "Üç kelimeyi de gir.";
      case "locked":
        return "Yappers kilitli. Kilidini aç, sonra tekrar dene.";
      case "stale":
        return "Bu sırada bu ayarlar değişti. Hiçbir şey değişmedi.";
      default:
        return "Yappers bunu yapamadı. Hiçbir şey değişmedi.";
    }
  },

  refusal: (code: string): string => {
    switch (code) {
      case "deadhand_recovery_proof_required":
        return "Önce kurtarma kelimelerini sakladığını göster.";
      case "deadhand_recovery_words_wrong":
        return "Bu kelimeler kurtarma cümlenle eşleşmiyor. Numaralara bakıp tekrar dene.";
      case "deadhand_recovery_words_unavailable":
        return "Bu cihazda denetlenecek kurtarma kelimeleri yok. Bunun yerine başka bir cihaz kullan.";
      case "deadhand_no_other_device":
        return "Hesabının kurulu başka bir cihazı yok. Kurtarma kelimelerini gir ya da önce başka bir cihaz eşleştir.";
      case "deadhand_duress_same_as_password":
        return "Bu senin uygulama parolan. Farklı bir baskı parolası seç.";
      case "deadhand_shortcut_invalid":
        return "Bu kısayol kullanılamaz. Ctrl, Alt ya da Win ile bir tuş seç.";
      case "deadhand_period_invalid":
        return "Sunulan sürelerden birini seç.";
      case "deadhand_panic_off":
        return "Panik kısayolu kapalı. Hiçbir şey silinmedi.";
      case "deadhand_wiping":
        return "Bir silme zaten sürüyor. Yappers birazdan yeniden başlar.";
      case "deadhand_failed":
        return "Yappers bunu yapamadı. Hiçbir şey değişmedi.";
      case "deadhand_wipe_unfinished":
        return "Yappers bir silmeyi bitiremedi. Bitene kadar hiçbir şey açılmaz: tekrar denemek için Yappers'ı yeniden başlat.";
      default:
        return "Yappers bunu yapamadı. Hiçbir şey değişmedi.";
    }
  },
};
