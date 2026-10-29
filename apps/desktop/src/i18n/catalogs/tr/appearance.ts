// Turkish catalog mirror of ../en/appearance.ts (see that file's own doc).

import type { MessageCatalog } from "../../types";

export const appearanceMessages: MessageCatalog["appearance"] = {
  experiences: {
    sky: {
      name: "Open Sky",
      description: "Yuvarlak pencerelerden gündüz şehirleri.",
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
      description: "Küre üstünde şehirler, ufukta ışıklar.",
    },
    pixel: {
      name: "Pixel City",
      description: "Her Space'in bir binası olan piksel şehir.",
    },
    relay: {
      name: "Relay",
      description: "Sinyal kapıları, siyah üstüne limon yeşili.",
    },
    terminal: {
      name: "Eşik",
      lang: "tr",
      description: "İki renkte gezegenler ve sakin bir çalışma alanı.",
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
    "terminal-dark": { name: "Eşik", lang: "tr" },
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
  dayNightSwitch: "Koyu modda farklı tema",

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

  materialGlass: "Cam",
  materialTinted: "Renkli",
  materialSolid: "Düz",

  motionSystem: "Sistem",
  motionFull: "Tam",
  motionReduced: "Azaltılmış",
  portalsFull: "Tam",
  portalsQuick: "Hızlı",
  portalsOff: "Kapalı",

  ambientOn: "Açık",
  ambientLow: "Düşük",
  ambientOff: "Kapalı",

  terminalColors: {
    title: "Eşik renkleri", note: "Mürekkep ve kâğıt · yalnızca bu cihazda.",
    presets: "Hazır çiftler", names: { classic: "Klasik", amber: "Kehribar", phosphor: "Fosfor",
      ice: "Buz mavisi", inverted: "Ters" },
    ink: "Mürekkep", paper: "Kâğıt", custom: (name: string) => `Özel ${name.toLocaleLowerCase("tr")}`,
    hex: "#FFCC66 gibi bir hex renk gir.",
    contrast: (ratio: string) => `Uygulanmadı: ${ratio}:1 kontrast. En az 7:1 seç.`,
    readable: "Okunaklı çift. Önizleme canlı; kaydetmek için değişiklikleri koru.", preview: "Renk önizlemesi",
    sample: "Ana sayfa", sampleBody: "Sohbetlerin için sakin bir yer.",
  },
  densityComfortable: "Rahat",
  densityCompact: "Sıkı",
};
