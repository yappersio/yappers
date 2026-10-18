// Turkish catalog mirror of ../en/appearance.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const appearanceMessages: MessageCatalog["appearance"] = {
  experiences: {
    sky: {
      name: "Open Sky",
      description: "Bulutların üstündeki yuvarlak pencerelerden gün ışığında şehirler.",
    },
    night: {
      name: "Night Transit",
      description: "Mavi saatte neon hatlar üzerinde istasyonlar.",
    },
    lens: {
      name: "Aperture",
      description: "Bir sıra kamera merceğinden görülen sakin sahneler.",
    },
    horizon: {
      name: "Horizon",
      description: "Kavisli bir kürede şehirler, ufukta işaret ışıkları.",
    },
    pixel: {
      name: "Pixel City",
      description: "Her Space'in bir simge yapı olduğu piksel bir silüet.",
    },
    relay: {
      name: "Relay",
      description: "Sinyal kapıları ve afiş yazıları, siyah üstüne limon yeşili.",
    },
  },
  // A look is its experience name (untranslated, lang="en") and, for a
  // derived scheme, a translated variant after `lookSeparator`.
  looks: {
    "sky-light": { name: "Open Sky" },
    "sky-dark": { name: "Open Sky", variant: "Alacakaranlık" },
    "night-dark": { name: "Night Transit" },
    "lens-light": { name: "Aperture" },
    "lens-dark": { name: "Aperture", variant: "Grafit" },
    "horizon-dark": { name: "Horizon" },
    "pixel-light": { name: "Pixel City" },
    "pixel-dark": { name: "Pixel City", variant: "Gece" },
    "relay-dark": { name: "Relay" },
  },
  lookSeparator: " · ",

  // The picker (design-system 10.12.3 and 10.13.1).
  pickerTitle: "Deneyimini seç",
  experienceGroupLabel: "Deneyim",
  schemeTagBoth: "Açık · Koyu",
  schemeTagDarkOnly: "Hep koyu",
  dayTag: "Açık mod",
  nightTag: "Koyu mod",
  activeTag: "Şu an",
  schemeLabel: "Açık veya koyu",
  schemeLight: "Açık",
  schemeDark: "Koyu",
  schemeSystem: "Windows'a uy",
  schemeSystemDevice: "Cihaz",
  schemeAlwaysDark: "Hep koyu",
  schemeFollowsWindows: "Windows'un açık ve koyu moduyla değişir",
  schemeFollowsDevice: "Cihazının açık ve koyu moduyla değişir",
  pairingLine: (day: string, night: string) => `Açık modda ${day}, koyu modda ${night}`,
  dayNightSwitch: "Koyu modda farklı bir tema kullan",
  dayNightDescription: "Yappers, Windows'un açık ve koyu modunu izler.",
  dayNightDeviceDescription: "Yappers, cihazının açık ve koyu modunu izler.",
  dayLookLabel: "Açık modda",
  nightLookLabel: "Koyu modda",
  lookPlaceholder: "Bir görünüm seçin",
  preparing: (name: string) => `${name} hazırlanıyor…`,
  applied: (name: string) => `${name} uygulandı`,

  // The Appearance settings section (design-system 10.12.3).
  title: "Görünüm",
  description: "Yappers'ın bu cihazda nasıl göründüğü.",
  onlyThisDevice: "Yalnızca bu cihazda",
  autoTunedNote: "Bu cihazın grafik donanımına göre seçildi",
  keepChanges: "Değişiklikleri koru",
  cancelPreview: "Vazgeç",
  saveFailed: "Görünüm bu cihaza kaydedilemedi.",
  loadFailed: "Görünüm yüklenemedi.",
  loadFailedDetail: "Yeniden dene. Sorun sürerse Yappers'ı yeniden yükle.",
  reload: "Yeniden yükle",
  homePlaceDescription: "Ana Sayfa, Kişiler, Etkinlik, Cihazlar ve Ayarlar'ın arkasındaki yer.",
  materialDescription: "Panellerin arkalarındaki yeri nasıl gösterdiği.",
  materialGlass: "Cam",
  materialTinted: "Renkli",
  materialSolid: "Düz",
  motionDeviceDescription: "Yappers'ın ne kadar hareket ettiği. Sistem, cihazının azaltılmış hareket ayarını izler.",
  motionSystem: "Sistem",
  motionFull: "Tam",
  motionReduced: "Azaltılmış",
  portalsFull: "Tam",
  portalsQuick: "Hızlı",
  portalsOff: "Kapalı",
  ambientDescription: "Arka planda süzülen bulutlar, ışıklar ve diğer hareketler.",
  ambientOn: "Açık",
  ambientLow: "Düşük",
  ambientOff: "Kapalı",
  densityDescription: "Satırların ve denetimlerin yüksekliği. Metin boyutu aynı kalır.",
  densityComfortable: "Rahat",
  densityCompact: "Sıkı",
};
