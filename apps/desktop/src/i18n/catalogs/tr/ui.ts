// Turkish catalog mirror of ../en/ui.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const uiMessages: MessageCatalog["ui"] = {
  field: {
    optional: "Opsiyonel",
  },
  secretField: {
    reveal: "Kelimeleri göster",
  },
  numberField: {
    decrement: "Azalt",
    increment: "Artır",
    range: (min: number, max: number) => `${min} ile ${max} arasında olmalı`,
  },
  searchField: {
    clear: "Aramayı temizle",
    resultCount: (count: number) => (count === 1 ? "1 sonuç" : `${count} sonuç`),
  },
  copyField: {
    copy: "Kopyala",
    copied: "Kopyalandı",
    failed: "Kopyalanamadı. Metni seçip kendiniz kopyalayın.",
  },
  fileTrigger: {
    choose: "Dosya seç",
  },
  tabs: {
    close: (label: string) => `${label} sekmesini kapat`,
  },
  shortcutRecorder: {
    record: "Kısayolu değiştir",
    listening: "Bir tuşa veya tuş birleşimine basın. İptal için Esc.",
    clear: "Kısayolu temizle",
    reserved: "Bu tuş birleşimi başka bir işlev için ayrılmış.",
  },
  disclosure: {
    expand: "Genişlet",
    collapse: "Daralt",
  },
  divider: {
    today: "Bugün",
  },
  toolbar: {
    messageActions: "Mesaj eylemleri",
  },
  liveRegion: {
    loading: "Yükleniyor",
  },
};
