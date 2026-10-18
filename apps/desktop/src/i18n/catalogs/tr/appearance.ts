// Turkish catalog mirror of ../en/appearance.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const appearanceMessages: MessageCatalog["appearance"] = {
  experiences: {
    sky: {
      name: "Open Sky",
      description: "Bulutların üstünden, yuvarlak pencerelerden gündüz şehirleri.",
    },
    night: {
      name: "Night Transit",
      description: "Alacakaranlıkta neon hatlar ve istasyonlar.",
    },
    lens: {
      name: "Aperture",
      description: "Kamera merceklerinden sakin sahneler.",
    },
    horizon: {
      name: "Horizon",
      description: "Yuvarlak bir dünyada şehirler, ufukta ışıklar.",
    },
    pixel: {
      name: "Pixel City",
      description: "Her Space'in bir binası olduğu piksel bir şehir.",
    },
    relay: {
      name: "Relay",
      description: "Sinyal kapıları ve tabelalar, siyah üstüne limon yeşili.",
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
  pickerTitle: "Temanı seç",
  experienceGroupLabel: "Tema",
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
  lookPlaceholder: "Bir tema seç",
  preparing: (name: string) => `${name} hazırlanıyor…`,
  applied: (name: string) => `${name} uygulandı`,

  // The Appearance settings section (design-system 10.12.3).
  title: "Görünüm",
  description: "Yappers bu cihazda nasıl görünsün.",
  onlyThisDevice: "Yalnızca bu cihazda",
  autoTunedNote: "Bu cihazın ekran kartına göre seçildi",
  keepChanges: "Değişiklikleri koru",
  cancelPreview: "Vazgeç",
  saveFailed: "Görünüm bu cihaza kaydedilemedi.",
  loadFailed: "Görünüm yüklenemedi.",
  loadFailedDetail: "Tekrar dene. Sorun sürerse Yappers'ı yeniden yükle.",
  reload: "Yeniden yükle",
  homePlaceDescription: "Ana sayfa, Kişiler, Etkinlik, Cihazlar ve Ayarlar'ın arka planı.",
  materialDescription: "Panellerin arka planı ne kadar gösterdiği.",
  materialGlass: "Cam",
  materialTinted: "Renkli",
  materialSolid: "Düz",
  motionDeviceDescription: "Ekrandaki hareketin miktarı. Sistem, cihazının hareketi azalt ayarına uyar.",
  motionSystem: "Sistem",
  motionFull: "Tam",
  motionReduced: "Azaltılmış",
  portalsFull: "Tam",
  portalsQuick: "Hızlı",
  portalsOff: "Kapalı",
  ambientDescription: "Arka planda süzülen bulutlar, ışıklar ve benzerleri.",
  ambientOn: "Açık",
  ambientLow: "Düşük",
  ambientOff: "Kapalı",
  densityDescription: "Satırların ve düğmelerin yüksekliği. Yazı boyutu değişmez.",
  densityComfortable: "Rahat",
  densityCompact: "Sıkı",
};
