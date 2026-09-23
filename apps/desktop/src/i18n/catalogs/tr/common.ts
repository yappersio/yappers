import type { MessageCatalog } from "../../types";

export const commonMessages: MessageCatalog["common"] = {
  appName: "Hub",
  appMark: "H",
  close: "Kapat",
  back: "Geri",
  save: "Kaydet",
  cancel: "İptal",
  retry: "Tekrar dene",
  loading: "Yükleniyor",
  unknownPeer: "Bilinmeyen eş",
  textEditing: {
    menuLabel: "Metin düzenleme eylemleri",
    undo: "Geri al",
    cut: "Kes",
    copy: "Kopyala",
    paste: "Yapıştır",
    selectAll: "Tümünü seç",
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
