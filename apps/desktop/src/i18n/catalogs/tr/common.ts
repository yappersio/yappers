import type { MessageCatalog } from "../../types";

export const commonMessages: MessageCatalog["common"] = {
  appName: "Yappers",
  close: "Kapat",
  back: "Geri",
  save: "Kaydet",
  cancel: "İptal",
  retry: "Tekrar dene",
  loading: "Yükleniyor",
  clear: "Temizle",
  notifications: "Bildirimler",
  toastCount: (count: number) => `\u00d7${count}`,
  resizePanel: "Paneli yeniden boyutlandır",
  unknownPeer: "Bilinmeyen eş",
  keys: {
    ctrl: "Ctrl",
  },
  textEditing: {
    menuLabel: "Metin düzenleme eylemleri",
    undo: "Geri al",
    cut: "Kes",
    copy: "Kopyala",
    paste: "Yapıştır",
    selectAll: "Tümünü seç",
  },
  dialog: {
    discardTitle: "Değişiklikler atılsın mı?",
    discardDescription: "Bu formdaki değişiklikleriniz kaydedilmedi.",
    discard: "Değişiklikleri at",
    keepEditing: "Düzenlemeye devam et",
  },
  confirm: {
    invalidated: "Bu öğe artık yok.",
  },
  windowMenu: {
    label: "Pencere",
    restore: "Geri yükle",
    minimize: "Simge durumuna küçült",
    maximize: "Ekranı kapla",
    close: "Kapat",
  },
  generation: (value: number) => `${value}. Nesil`,
  units: {
    byte: "B",
    kibibyte: "KB",
    mebibyte: "MB",
    gibibyte: "GB",
    gibibyteLong: "GiB",
    mebibytesPerSecond: "MiB/s",
    day: "gün",
  },
};
