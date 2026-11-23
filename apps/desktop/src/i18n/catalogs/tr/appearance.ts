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
      name: "Threshold",
      lang: "en",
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
    "terminal-dark": { name: "Threshold", lang: "en" },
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
  schemeSystem: "Cihaz",
  pairingLine: (day: string, night: string) => `Açık modda ${day}, koyu modda ${night}`,
  dayNightSwitch: "Koyu modda farklı görünüm",

  dayLookLabel: "Açık modda",
  nightLookLabel: "Koyu modda",
  lookPlaceholder: "Bir görünüm seç",
  preparing: (name: string) => `${name} hazırlanıyor…`,
  applied: (name: string) => `${name} uygulandı`,

  // The Appearance settings section (design-system 10.12.3).
  title: "Görünüm",
  description: "Yappers bu cihazda nasıl görünsün.",
  onlyThisDevice: "Yalnızca bu cihazda",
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

  theme: {
    title: "Tema",
    description: "Bir düzenin renklerini değiştirir. Düzenin kendisi yerleşik kalır.",
    installed: "Kurulu tema",
    none: "Yok. Düzenin kendi renkleri kullanılıyor.",
    by: (author: string) => `Yapan: ${author}`,
    layout: (look: string) => `Düzen: ${look}`,
    inactive: (look: string) => `Yalnızca ${look} düzeninde`,
    previewing: (name: string) => `${name} önizleniyor`,
    import: "Tema içe aktar…",
    chooseFile: "Tema dosyası seç…",
    importHint: "Güvendiğin birinden aldığın JSON tema dosyasını seç.",
    export: "Temayı dışa aktar",
    remove: "Temayı kaldır",
    builtIn: "Threshold hazır temaları",
    builtInHint: "Threshold düzeninde yerleşik veri temaları.",
    presetNames: {
      classic: "Klasik", amber: "Kehribar", phosphor: "Fosfor",
      ice: "Buz mavisi", inverted: "Ters",
    },
    installTitle: "Bu tema kurulsun mu?",
    installBody: (name: string, author: string, look: string) =>
      `“${name}” (${author}) bu cihazda ${look} düzeni için kaydedilecek.`,
    installAction: "Temayı kur",
    removeTitle: "Bu tema kaldırılsın mı?",
    removeBody: "Düzenin kendi renkleri geri gelir. Temayı daha sonra yeniden içe aktarabilirsin.",
    removeAction: "Temayı kaldır",
    removedToast: "Tema kaldırıldı.",
    exportedToast: "Tema dışa aktarıldı.",
    exportFailed: "Tema dışa aktarılamadı.",
    previewFailed: "Tema önizlenemedi.",
    saveFailed: "Tema bu cihaza kaydedilemedi.",
    authorYappers: "Yappers",
    errors: {
      size: (kb: number) => `Tema dosyası ${kb} KB sınırından büyük.`,
      json: "Dosya geçerli JSON değil.",
      shape: "Dosya bir Yappers tema dosyası değil.",
      format: "Bu tema biçimi desteklenmiyor.",
      name: "Tema adı 1–64 karakter olmalı.",
      author: "Yazar adı 1–64 karakter olmalı.",
      base: "Temanın seçtiği düzen yok.",
      scheme: "Temanın açık/koyu seçimi geçersiz.",
      look: "Bu düzenin o açık/koyu sürümü yok.",
      colours: "Renk listesi geçersiz.",
      empty: "Tema hiçbir renk ya da yapı seçimi içermiyor.",
      token: (token: string) => `Bilinmeyen renk: ${token}.`,
      value: (token: string) => `${token} bu tür için geçerli bir değer değil.`,
      forbidden: (token: string) => `${token} izin verilmeyen bir değer kullanıyor.`,
      contrast: (foreground: string, background: string, ratio: string, floor: string) =>
        `${foreground}, ${background} üzerinde ${ratio}:1 kontrast veriyor; en az ${floor}:1 olmalı.`,
      cycle: (token: string) => `${token} kendine başvuruyor.`,
      structure: (key: string) => `Geçersiz yapı seçimi: ${key}.`,
    },
  },
  densityComfortable: "Rahat",
  densityCompact: "Sıkı",
};
