// Turkish catalog mirror of ../en/ui.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const uiMessages: MessageCatalog["ui"] = {
  field: {
    optional: "İsteğe bağlı",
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
    clear: "Temizle",
    resultCount: (count: number) => (count === 1 ? "1 sonuç" : `${count} sonuç`),
  },
  copyField: {
    copy: "Kopyala",
    copied: "Kopyalandı",
    failed: "Kopyalanamadı. Metni seçip kendin kopyala.",
  },
  fileTrigger: {
    choose: "Dosya seç",
  },
  tabs: {
    close: (label: string) => `${label} sekmesini kapat`,
  },
  shortcutRecorder: {
    record: "Kısayolu değiştir",
    listening: "Bir tuşa ya da tuş bileşimine bas. İptal için Esc.",
    clear: "Kısayolu temizle",
    reserved: "Bu tuş bileşimi başka bir iş için ayrılmış.",
  },
  disclosure: {
    expand: "Genişlet",
    collapse: "Daralt",
  },
  divider: {
    today: "Bugün",
  },
  toolbar: {
    messageActions: "Mesaj işlemleri",
  },
  liveRegion: {
    loading: "Yükleniyor",
  },
};
