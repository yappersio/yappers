import type { MessageCatalog } from "../../types";

// Turkish catalog mirror of ../en/wordFilter.ts.

export const wordFilterMessages: MessageCatalog["wordFilter"] = {
  section: {
    filterTitle: "Kelime filtresi",
    filterLead:
      "Bu Space'te kelimeleri maskele, incelemeye al ya da engelle.",
    honesty:
      "Değiştirilmiş bir uygulama bekletilen mesajları yine de okuyabilir.",
    loading: "Kelime filtresi yükleniyor",
    loadFailedTitle: "Kelime filtresi yüklenemedi",
    noPermission: "Kelime filtresini değiştirmek için “Mesajları yönet” izni gerekir.",

    addLabel: "Kelime ekle",
    addPlaceholder: "spam, spam*",
    addHint:
      "Virgülle ayır. Sonuna * koyarsan onunla başlayanlar da yakalanır: salak*.",
    addAction: "Ekle",
    actionLabel: "Bir mesajda bunlardan biri varsa",
    actions: {
      mask: "Maskele",
      hold: "İncelemeye al",
      block: "Engelle",
    },
    actionHints: {
      mask: "Her mesajda kelimenin yerine *** gösterir.",
      hold: "Onaylanana kadar yazarı ve moderatörler dışında herkesten gizler.",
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
          return "Çok uzun: kelimeyi kısalt.";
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
      "Hazır küfür listeleri. Kelimeleri gösterilmez.",
    presetNames: { english: "İngilizce liste", turkish: "Türkçe liste" },
    presetOff: "Kapalı",

    holdDaysLabel: "Bekletilen mesajların süresi",
    holdDaysUnit: "gün",
    holdDaysHint:
      "Kimsenin onaylamadığı mesajlar bu kadar gün sonra herkes için silinir (1–90).",
    holdDaysRange: "1 ile 90 gün arasında.",
    holdDaysDecrement: "Bir gün az",
    holdDaysIncrement: "Bir gün fazla",

    limits: (count: number, max: number, bytes: number): string =>
      `${count} / ${max.toLocaleString("tr-TR")} kelime. Her kelime en fazla ${bytes} bayt.`,
    save: "Filtreyi kaydet",
    revert: "Geri al",
    saved: "Kelime filtresi kaydedildi.",
    nothingChanged: "Hiçbir şey değişmedi.",
    saveFailed: "Kelime filtresi kaydedilemedi.",
    changedElsewhereTitle: "Filtre başka yerde değişti",
    changedElsewhere:
      "Başka bir moderatör değişiklik kaydetti. Yeniden yükle; seninkiler gider.",
    reload: "Yeniden yükle",
    saveConfirmTitle: "Filtre kaydedilsin mi?",
    saveConfirmDetail: (removedWords: number, offLists: number): string => {
      const parts: string[] = [];
      if (removedWords > 0) parts.push(`${removedWords} kelime`);
      if (offLists > 0) parts.push(`${offLists} yerleşik liste`);
      return `${parts.join(" ve ")} bu Space'teki herkes için filtrelenmeyi bırakacak.`;
    },
    saveOverwriteDetail:
      "Bu arada başka bir moderatör değiştirdi. Kaydedersen onunkiler gider.",
    saveConfirmAction: "Kaydet",
    saveChanged: "Bu arada kelime filtresi değişti. Hiçbir şey kaydedilmedi.",

    queueTitle: "Bekleyen mesajlar",
    queueLead:
      "Bekleyen mesajlar burada; yalnızca yazarı ve moderatörler görür.",
    queueEmpty: "İncelemede bekleyen bir şey yok.",
    queueLoading: "Bekleyen mesajlar yükleniyor",
    queueFailedTitle: "Bekleyen mesajlar yüklenemedi",
    queueRefresh: "Yenile",
    queueTruncated: "En yeni 200 gösteriliyor.",
    queueChannel: (name: string): string => `#${name}`,
    queueUnknownChannel: "görmediğin bir kanal",
    queueMatched: (entries: string): string => `Eşleşen: ${entries}`,
    queueReasons: (reasons: string): string => `Şunun için tutuldu: ${reasons}`,
    reasons: {
      link: "bağlantılar",
      mentions: "anmalar",
      repeat: "tekrarlanan metin",
      rate: "mesaj hızı",
    },
    queueNotReadable: "Bu mesaj bu cihazda henüz okunamıyor.",
    queueCount: (count: number): string => `${count} mesaj`,
    approve: "Onayla",
    approveLabel: (author: string): string => `${author} kişisinin mesajını onayla`,
    deleteHeld: "Sil",
    deleteLabel: (author: string): string => `${author} kişisinin mesajını sil`,
    approveGone: "Bu mesaj artık incelemede beklemiyor.",
    approveFailed: "Mesaj onaylanamadı.",
    deleteFailed: "Mesaj silinemedi.",
    deleteConfirmTitle: "Mesaj silinsin mi?",
    deleteConfirmDetail: "Yazarı dahil herkes için silinir. Geri alınamaz.",
    deleteConfirmAction: "Mesajı sil",
    deleteGone: "Bu mesaj zaten silinmiş.",
    approved: "Mesaj onaylandı.",
    deleted: "Mesaj silindi.",
    selectAll: "Tümünü seç",
    selectRow: (author: string): string => `${author} kişisinin mesajını seç`,
    selectedCount: (count: number): string => `${count} seçili`,
    approveSelected: "Seçilenleri onayla",
    deleteSelected: "Seçilenleri sil",
    approvedMany: (count: number): string => `${count} mesaj onaylandı.`,
    approveManyPartial: (done: number, failed: number): string =>
      `${done} onaylandı, ${failed} onaylanamadı.`,
    deletedMany: (count: number): string => `${count} mesaj silindi.`,
    deleteManyPartial: (done: number, failed: number): string =>
      `${done} silindi, ${failed} silinemedi.`,
    deleteManyConfirmTitle: (count: number): string => `${count} bekleyen mesaj silinsin mi?`,
    deleteManyConfirmAction: (count: number): string => `${count} mesajı sil`,
    heldNotice: (count: number): string => `${count} bekleyen mesaj`,
    heldNoticeReview: "İncele",
    heldMenuEntry: (count: number): string => `Bekleyen mesajlar (${count})`,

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
