import type { MessageCatalog } from "../../types";

// Turkish catalog mirror of ../en/wordFilter.ts.

export const wordFilterMessages: MessageCatalog["wordFilter"] = {
  section: {
    filterTitle: "Kelime filtresi",
    filterLead:
      "Bu Space'te gizlenecek, incelemeye alınacak ya da engellenecek kelimeleri seç. Her üyenin Yappers'ı aynı listeyi uygular.",
    honesty:
      "Yappers bekletilen mesajları göstermez; ama kanalın anahtarları her üyede olduğundan değiştirilmiş bir uygulama onları yine de okuyabilir.",
    loading: "Kelime filtresi yükleniyor",
    loadFailedTitle: "Kelime filtresi yüklenemedi",
    noPermission: "Kelime filtresini değiştirmek için “Mesajları yönet” izni gerekir.",

    addLabel: "Kelime ekle",
    addPlaceholder: "spam, salak*",
    addHint:
      "Kelimeleri virgülle ayır. Sonuna * koyarsan onunla başlayan her kelime yakalanır: salak*, “salaklar”ı da yakalar.",
    addAction: "Ekle",
    actionLabel: "Bir mesajda bunlardan biri varsa",
    actions: {
      mask: "Maskele",
      hold: "İncelemeye al",
      block: "Engelle",
    },
    actionHints: {
      mask: "Kelimenin yerine *** gösterir.",
      hold: "Biri onaylayana kadar mesajı yazarı ve moderatörler dışında herkesten gizler.",
      block:
        "Mesajı bekletir; ayrıca gönderen, kelime yüzünden mesajı gönderemez.",
    },
    entryProblem: (problem: string, label = ""): string => {
      switch (problem) {
        case "empty":
          return "Önce bir kelime yaz.";
        case "star":
          return "Yalnızca sonda * olabilir, spam* gibi.";
        case "too_long":
          return "Çok uzun: bir kelime en fazla 64 bayt olabilir.";
        case "control":
          return "Satır sonlarını ve özel karakterleri kaldır.";
        case "no_letter":
          return "Bir kelimede en az bir harf ya da rakam olmalı.";
        case "duplicate":
          return `"${label}" listede zaten var.`;
        case "limit":
          return "Liste dolu: en fazla 1.000 kelime.";
        default:
          return "Bu kelime eklenemiyor.";
      }
    },
    added: (count: number): string => `${count} kelime eklendi.`,
    groupTitle: (action: "mask" | "hold" | "block", count: number): string => {
      const name =
        action === "mask" ? "Maskelenen" : action === "hold" ? "İncelemeye alınan" : "Engellenen";
      return `${name} (${count})`;
    },
    noEntries: "Henüz kelime yok. Yukarıdan ekle ya da yerleşik bir listeyi aç.",
    removeEntry: (label: string): string => `${label} kelimesini kaldır`,
    prefixEntry: (label: string): string => `${label}, onunla başlayan her kelime`,

    presetsTitle: "Yerleşik listeler",
    presetsLead:
      "Yappers ile gelen küfür listeleri. Kelimeleri gösterilmez, aynı kurallar uygulanır.",
    presetNames: { english: "İngilizce liste", turkish: "Türkçe liste" },
    presetOff: "Kapalı",

    holdDaysLabel: "Bekletilen mesajların süresi",
    holdDaysUnit: "gün",
    holdDaysHint:
      "Kimsenin onaylamadığı mesaj bu kadar gün sonra herkes için silinir (1–90).",
    holdDaysRange: "1 ile 90 gün arasında.",
    holdDaysDecrement: "Bir gün az",
    holdDaysIncrement: "Bir gün fazla",

    limits: (count: number, max: number, bytes: number): string =>
      `${count} / ${max.toLocaleString("tr-TR")} kelime. Her kelime en fazla ${bytes} bayt.`,
    save: "Kelime filtresini kaydet",
    revert: "Değişiklikleri geri al",
    saved: "Kelime filtresi kaydedildi.",
    nothingChanged: "Hiçbir şey değişmedi.",
    saveFailed: "Kelime filtresi kaydedilemedi.",
    changedElsewhereTitle: "Kelime filtresi başka yerde değişti",
    changedElsewhere:
      "Sen düzenlerken başka bir moderatör değişiklik kaydetti. Görmek için yeniden yükle; kaydedilmemiş değişikliklerin gider.",
    reload: "Yeniden yükle",
    saveConfirmTitle: "Kelime filtresi kaydedilsin mi?",
    saveConfirmDetail: (removedWords: number, offLists: number): string => {
      const parts: string[] = [];
      if (removedWords > 0) parts.push(`${removedWords} kelime`);
      if (offLists > 0) parts.push(`${offLists} yerleşik liste`);
      return `${parts.join(" ve ")} bu Space'teki herkes için filtrelenmeyi bırakacak.`;
    },
    saveOverwriteDetail:
      "Sen düzenlerken başka bir moderatör filtreyi değiştirdi. Kaydedersen onun değişikliklerinin yerine seninkiler geçer.",
    saveConfirmAction: "Kaydet",
    saveChanged: "Bu arada kelime filtresi değişti. Hiçbir şey kaydedilmedi.",

    queueTitle: "İncelemede bekleyenler",
    queueLead:
      "“İncelemeye al” ya da “Engelle” kelimesine takılan mesajlar burada bekler; yazarı ve moderatörler dışında kimse görmez. Herkese göstermek için onayla ya da sil.",
    queueEmpty: "İncelemede bekleyen bir şey yok.",
    queueLoading: "Bekletilen mesajlar yükleniyor",
    queueFailedTitle: "Bekletilen mesajlar yüklenemedi",
    queueRefresh: "Yenile",
    queueTruncated: "En yeni 200 gösteriliyor.",
    queueChannel: (name: string): string => `#${name}`,
    queueUnknownChannel: "görmediğin bir kanal",
    queueMatched: (entries: string): string => `Eşleşen: ${entries}`,
    queueNotReadable: "Bu mesaj bu cihazda henüz okunamıyor.",
    queueCount: (count: number): string => `${count} mesaj`,
    approve: "Onayla",
    approveLabel: (author: string): string => `${author} kişisinin mesajını onayla`,
    deleteHeld: "Sil",
    deleteLabel: (author: string): string => `${author} kişisinin mesajını sil`,
    approveGone: "Bu mesaj artık incelemede beklemiyor.",
    approveFailed: "Mesaj onaylanamadı.",
    deleteFailed: "Mesaj silinemedi.",
    deleteConfirmTitle: "Bu bekletilen mesaj silinsin mi?",
    deleteConfirmDetail: "Yazarı dahil herkes için silinir. Geri alınamaz.",
    deleteConfirmAction: "Mesajı sil",
    deleteGone: "Bu mesaj zaten silinmiş.",
    approved: "Mesaj onaylandı.",
    deleted: "Mesaj silindi.",

    timeLeft: (unit: "days" | "hours" | "minutes" | "soon" | "expired", count: number): string => {
      switch (unit) {
        case "days":
          return `${count} gün kaldı`;
        case "hours":
          return `${count} saat kaldı`;
        case "minutes":
          return `${count} dakika kaldı`;
        case "soon":
          return "Bir dakikadan az kaldı";
        case "expired":
          return "Süresi doldu";
      }
    },
  },

  note: {
    waiting: "İncelemede bekliyor",
    forAuthor: "Bir moderatör onaylayana kadar yalnızca sen ve moderatörler görebilir.",
    forModerator: "Biri onaylayana kadar yalnızca yazarı ve moderatörler görebilir.",
    matched: (entries: string): string => `Eşleşen: ${entries}`,
    approve: "Onayla",
    deleteHeld: "Sil",
  },

  composer: {
    blocked: (entries: string): string =>
      `Bu Space şunlara izin vermiyor: ${entries}. Göndermek için mesajı değiştir.`,
    heldTitle: "İncelemede bekliyor",
    held: (entries: string): string =>
      `Başkaları görmeden önce bir moderatörün onaylaması gerekiyor. Takılan kelimeler: ${entries}.`,
  },
};
