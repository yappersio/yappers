import type { MessageCatalog } from "../../types";

// Turkish catalog mirror of ../en/wordFilter.ts.

export const wordFilterMessages: MessageCatalog["wordFilter"] = {
  section: {
    filterTitle: "Kelime filtresi",
    filterLead:
      "Bu Space'in maskelediği, incelemeye aldığı ya da engellediği kelimeleri seç. Her üyenin Yappers'ı aynı listeyi uygular.",
    honesty:
      "Yappers, tutulan mesajların görünmesini engeller; ama değiştirilmiş bir uygulama, kanalın anahtarları her üyede olduğu için tutulan bir mesajı kendi cihazında yine de okuyabilir.",
    loading: "Kelime filtresi yükleniyor",
    loadFailedTitle: "Yappers kelime filtresini okuyamadı",
    noPermission: "Kelime filtresini değiştirmek için Mesajları denetle izni gerekir.",

    addLabel: "Kelime ekle",
    addPlaceholder: "spam, salak*",
    addHint:
      "Kelimeleri virgülle ayır. Bir kelimenin sonuna * koyarsan onunla başlayan her kelimeyle eşleşir: salak* kelimesi salaklar'ı da yakalar.",
    addAction: "Ekle",
    actionLabel: "Bir mesajda bunlardan biri varsa",
    actions: {
      mask: "Maskele",
      hold: "İncelemeye al",
      block: "Engelle",
    },
    actionHints: {
      mask: "Kelimenin yerine her mesajda *** gösterir.",
      hold: "Mesajı, biri onaylayana kadar yazarı ve denetçiler dışında herkesten gizler.",
      block:
        "Onu da tutar; ayrıca gönderenin Yappers'ı kelimeyi söyleyerek göndermeyi reddeder.",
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
          return "Satır sonlarını ve denetim karakterlerini kaldır.";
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
      "Yappers ile gelen yaygın küfür listeleri. Kelimeleri gösterilmez ve aynı eylemleri alırlar.",
    presetNames: { english: "İngilizce liste", turkish: "Türkçe liste" },
    presetOff: "Kapalı",

    holdDaysLabel: "Tutulan mesajlar bekler",
    holdDaysUnit: "gün",
    holdDaysHint:
      "Kimsenin onaylamadığı tutulan bir mesaj, bu kadar gün sonra herkes için silinir (1 ile 90 arası).",
    holdDaysRange: "1 ile 90 gün arasında.",
    holdDaysDecrement: "Bir gün az",
    holdDaysIncrement: "Bir gün fazla",

    limits: (count: number, max: number, bytes: number): string =>
      `${count} / ${max.toLocaleString("tr-TR")} kelime. Her kelime en fazla ${bytes} bayt.`,
    save: "Kelime filtresini kaydet",
    revert: "Değişiklikleri geri al",
    saved: "Kelime filtresi kaydedildi.",
    nothingChanged: "Hiçbir şey değişmedi.",
    saveFailed: "Yappers kelime filtresini kaydedemedi.",
    changedElsewhereTitle: "Kelime filtresi başka yerde değişti",
    changedElsewhere:
      "Sen düzenlerken başka bir denetçi bir değişiklik kaydetti. Görmek için yeniden yükle; kaydedilmemiş değişikliklerin kaybolur.",
    reload: "Yeniden yükle",
    saveConfirmTitle: "Kelime filtresi kaydedilsin mi?",
    saveConfirmDetail: (removedWords: number, offLists: number): string => {
      const parts: string[] = [];
      if (removedWords > 0) parts.push(`${removedWords} kelime`);
      if (offLists > 0) parts.push(`${offLists} yerleşik liste`);
      return `${parts.join(" ve ")} bu Space'teki herkes için filtrelenmeyi bırakacak.`;
    },
    saveOverwriteDetail:
      "Sen düzenlerken başka bir denetçi kelime filtresini değiştirdi. Kaydedersen onun değişikliklerinin yerini seninkiler alır.",
    saveConfirmAction: "Kaydet",
    saveChanged: "Sen karar verirken kelime filtresi değişti. Hiçbir şey kaydedilmedi.",

    queueTitle: "İncelemede bekleyenler",
    queueLead:
      "Bir İncelemeye al ya da Engelle kelimesiyle eşleşen mesajlar burada bekler; yazarı ve denetçiler dışında kimse görmez. Birini herkese göstermek için onayla ya da sil.",
    queueEmpty: "İncelemede bekleyen bir şey yok.",
    queueLoading: "Tutulan mesajlar yükleniyor",
    queueFailedTitle: "Yappers tutulan mesajları okuyamadı",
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
    approveFailed: "Yappers mesajı onaylayamadı.",
    deleteFailed: "Yappers mesajı silemedi.",
    deleteConfirmTitle: "Bu tutulan mesaj silinsin mi?",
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
    forAuthor: "Bir denetçi onaylayana kadar yalnızca sen ve denetçiler görebilir.",
    forModerator: "Biri onaylayana kadar yalnızca yazarı ve denetçiler görebilir.",
    matched: (entries: string): string => `Eşleşen: ${entries}`,
    approve: "Onayla",
    deleteHeld: "Sil",
  },

  composer: {
    blocked: (entries: string): string =>
      `Bu Space şunlara izin vermiyor: ${entries}. Göndermek için mesajı değiştir.`,
    heldTitle: "İncelemede bekliyor",
    held: (entries: string): string =>
      `Başkaları görmeden önce bir denetçinin onaylaması gerekiyor. Şunlar var: ${entries}.`,
  },
};
