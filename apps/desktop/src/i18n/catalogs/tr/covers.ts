import type { CoverEncodeFailure } from "../../../features/scopedSpaces/coverEncoding";

export const coversMessages = {
  bannerLabel: "Space afişi",
  coverLabel: "Kapak",
  bannerHint: "Kanal listesinin üstünde her üyeye gösterilir. En fazla 1600 x 400 piksel, 400 KB.",
  coverHint: "Kanal başlığının arkasında her üyeye gösterilir. En fazla 1600 x 400 piksel, 400 KB.",
  choose: "Görsel seç",
  replace: "Görseli değiştir",
  remove: "Kaldır",
  save: "Kaydet",
  saveFocal: "Odak noktasını kaydet",
  cancel: "Vazgeç",
  opening: "Görsel açılıyor…",
  preparing: "Görsel hazırlanıyor…",
  saving: "Kaydediliyor…",
  saved: (banner: boolean): string => (banner ? "Afiş kaydedildi." : "Kapak kaydedildi."),
  removed: (banner: boolean): string => (banner ? "Afiş kaldırıldı." : "Kapak kaldırıldı."),
  removeTitle: (banner: boolean): string => (banner ? "Space afişi kaldırılsın mı?" : "Kanal kapağı kaldırılsın mı?"),
  removeDetail: (banner: boolean): string => (banner ? "Herkes bunun yerine Space'in simgesini ya da üretilmiş görselini görür." : "Kanal başlığı görselsiz gösterilir."),
  removeConfirm: (banner: boolean): string => (banner ? "Afişi kaldır" : "Kapağı kaldır"),
  loading: "Görsel diğer üyelerden alınıyor…",
  failed: "Görsel henüz alınamadı. Tekrar deneniyor…",
  focalLabel: "Odak noktası",
  focalValue: (x: number, y: number): string => `Yatay %${x}, dikey %${y}`,
  focalHelp: "Kırpıldığında görünür kalacak kısmı seçmek için görsele tıkla ya da sürükle; ya da ok tuşlarını kullan (küçük adımlar için Shift).",
  encodeError: (reason: CoverEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "Bu görsel yeterince küçültülemedi (400 KB). Başka bir tane dene.";
      case "unsupported":
        return "Bu cihaz görseli desteklenen bir biçimde hazırlayamadı.";
      case "aborted":
        return "Görseli hazırlama iptal edildi.";
    }
  },
} as const;
