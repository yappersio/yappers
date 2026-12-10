import type { MessageCatalog } from "../../types";
import { daDe } from "../../turkishHarmony";

export const commonMessages: MessageCatalog["common"] = {
  appName: "Yappers",
  close: "Kapat",
  back: "Geri",
  details: "Ayrıntılar",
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
    pasteFailed: "Yapıştırılamadı. Bunun yerine Ctrl+V'ye bas.",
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
      text: "Cihazın birine doğrudan ulaşamadığında aktarma sunucusu şifreli trafiği iletir. Hiçbir şeyi okuyamaz. Herkes kendi bağımsız aktarma sunucusunu kurabilir.",
    },
    spaceRelays: {
      label: "Space aktarma sunucuları nedir?",
      text: "Bu Space'in üyelerine önerdiği aktarma sunucuları. Kendi bağlantı ayarların her zaman önce gelir.",
    },
    mailbox: {
      label: "Posta kutusu nedir?",
      text: "Yappers kapalıyken sana gelen şifreli mesajları saklar, döndüğünde teslim eder. Mesajları okuyamaz. Herkes kendi posta kutusu sunucusunu kurup kullanabilir.",
    },
    contribution: {
      label: "Kopya nedir?",
      text: "Cihazın açtığın Space dosyalarının şifreli kopyalarını tutar ve diğer üyelere iletir; böylece gönderen çevrimdışıyken de dosyalar açılır. Özel mesaj dosyaları hiç aktarılmaz.",
    },
    privateMode: {
      label: "Gizli mod nedir?",
      text: "Gizli modda her şey aktarma sunucuları üzerinden geçer; kimse IP adresini göremez. Arama ve ekran paylaşımının kalitesi düşebilir. Herkes kendi bağımsız aktarma sunucusunu kurabilir.",
    },
    trustedFriend: {
      label: "Güvenilir arkadaş nedir?",
      text: "Cihazlarına erişimi kaybedersen, arkadaşının sakladığı yedeklerini kurtarma kelimelerinle giriş yaptıktan sonra geri alabilirsin. Yedekler periyodik olarak güncellenir.",
    },
    trustedPending: {
      label: "Ne bekleniyor?",
      text: (name: string) =>
        `${name} ${daDe(name)} seni güvenilir arkadaş yapınca, cihazlarına erişimin kaybolursa verilerini arkadaşlarından indirebilirsin.`,
    },
    mirror: {
      label: "Ayna nedir?",
      text: "Ayna cihaz, Space'in mesajlarını ve dosyalarını tutar ve üyelere sunar; böylece diğerleri çevrimdışıyken de Space erişilebilir kalır.",
    },
    spaceWaker: {
      label: "Uyuyan üyeleri uyandırmak ne yapar?",
      text: "Bu cihaz Space'teki yeni etkinliği izler ve uyuyan her üyenin kendi posta kutusundan içeriksiz bir uyandırma ister. Telefonları bildirimi kendisi alıp gösterir. Bunu yalnızca Space'in sahibi, bir yönetici ya da bir ayna yapabilir.",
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
    theme: {
      label: "Tema nedir?",
      text: "Tema dosyası yerleşik bir düzenin renklerini değiştirir. Renkleri ve birkaç yapı seçimini değiştirebilir; düzeni, davranışı ya da uygulamanın güvenlik yüzeylerini değiştiremez.",
    },
  },
  units: {
    byte: "B",
    kibibyte: "KB",
    mebibyte: "MB",
    gibibyte: "GB",
    tebibyte: "TB",
    mebibytesPerSecond: "MB/sn",
    day: "gün",
  },
  fileFilters: {
    zip: "ZIP arşivi",
    text: "Metin",
    backup: "Yappers hesap yedeği",
  },
};
