import type { MessageCatalog } from "../../types";

export const commonMessages: MessageCatalog["common"] = {
  appName: "Yappers",
  close: "Kapat",
  back: "Geri",
  save: "Kaydet",
  cancel: "Vazgeç",
  retry: "Tekrar dene",
  loading: "Yükleniyor",
  clear: "Temizle",
  notifications: "Bildirimler",
  toastCount: (count: number) => `\u00d7${count}`,
  resizePanel: "Paneli yeniden boyutlandır",
  unknownPeer: "Bilinmeyen kişi",
  keys: {
    ctrl: "Ctrl",
  },
  textEditing: {
    menuLabel: "Metin düzenleme",
    undo: "Geri al",
    cut: "Kes",
    copy: "Kopyala",
    paste: "Yapıştır",
    selectAll: "Tümünü seç",
  },
  dialog: {
    discardTitle: "Değişiklikler atılsın mı?",
    discardDescription: "Değişikliklerin kaydedilmedi.",
    discard: "Değişiklikleri at",
    keepEditing: "Düzenlemeye dön",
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
  infoTips: {
    relay: {
      label: "Aktarma sunucusu nedir?",
      text: "Cihazın birine doğrudan ulaşamadığında aktarma sunucusu şifreli trafiği iletir. Hiçbir şeyi okuyamaz.",
    },
    spaceRelays: {
      label: "Space aktarma sunucuları nedir?",
      text: "Bu Space'in üyelerine önerdiği aktarma sunucuları. Kendi bağlantı ayarların her zaman önce gelir.",
    },
    mailbox: {
      label: "Posta kutusu nedir?",
      text: "Yappers kapalıyken sana gelen şifreli mesajları saklar, döndüğünde teslim eder. Mesajları okuyamaz.",
    },
    contribution: {
      label: "Kopya nedir?",
      text: "Cihazın açtığın Space dosyalarının şifreli kopyalarını tutar ve diğer üyelere iletir; böylece gönderen çevrimdışıyken de dosyalar açılır.",
    },
    privateMode: {
      label: "Gizli mod nedir?",
      text: "Gizli mod her şeyi Yappers sunucuları üzerinden geçirir; kimse IP adresini göremez. Arama ve ekran paylaşımının kalitesi düşebilir.",
    },
    trustedFriend: {
      label: "Güvenilir arkadaş nedir?",
      text: "Güvenilir arkadaş, hesap yedeğinin şifreli bir kopyasını saklar; cihazlarını kaybedersen hesabını geri alabilirsin. Mesajlarını da yedeğini de okuyamaz.",
    },
    trustedPending: {
      label: "Ne bekleniyor?",
      text: (name: string) =>
        `${name} seni de güvenilir arkadaş yapınca birbirinizin şifreli hesap yedeğini saklarsınız; cihazlarını kaybedersen hesabını geri alabilirsin. İkiniz de yedekleri okuyamazsınız.`,
    },
    mirror: {
      label: "Ayna nedir?",
      text: "Ayna cihaz, Space'in mesajlarını ve dosyalarını tutar ve üyelere sunar; böylece diğerleri çevrimdışıyken de Space erişilebilir kalır.",
    },
    cache: {
      label: "Önbellek nedir?",
      text: "Space'lerde açtığın başkalarına ait dosyalar; bir dahaki sefere hemen açılsın diye bu cihazda tutulur. Sohbet dosyaların ayrı tutulur.",
    },
    devicePairing: {
      label: "Cihaz eşleştirme nedir?",
      text: "Eşleştirme hesabına başka bir telefon ya da bilgisayar ekler. Sohbetlerin ve Space'lerin oraya da gelir; istediğin zaman kaldırabilirsin.",
    },
    accountId: {
      label: "Hesap kimliği nedir?",
      text: "Hesabının kalıcı kimliği. Arkadaş eklerken, kendi sunucunu kurarken ya da destek isterken paylaşabilirsin. Hiç değişmez.",
    },
  },
  units: {
    byte: "B",
    kibibyte: "KB",
    mebibyte: "MB",
    gibibyte: "GB",
    gibibyteLong: "GB",
    mebibytesPerSecond: "MB/sn",
    day: "gün",
  },
};
