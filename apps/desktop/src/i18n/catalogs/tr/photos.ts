import { commandErrorMessage } from "../../commandErrors";
// Turkish catalog mirror of ../en/photos.ts (see that file's own doc).

import type { PhotoEncodeFailure } from "../../../shared/ui/photo/photoEncoding";
import type { PhotoReadError } from "../../../shared/ui/photo/photoSource";
import type { MessageCatalog } from "../../types";



export const photosMessages: MessageCatalog["photos"] = {
  // The crop dialog.
  cropStageLabel:
    "Fotoğrafı kırp. Taşımak için sürükle ya da ok tuşlarını kullan. Kaydırma, çubuk ya da artı ve eksi tuşları yakınlaştırır.",
  cropHelp: "Taşımak için sürükle. Yakınlaştırmak için kaydır ya da çubuğu kullan.",
  zoom: "Yakınlaştırma",
  zoomValue: (value: number) => `%${Math.round(value * 100)}`,
  opening: "Görsel açılıyor…",
  chooseAnother: "Başka bir görsel seç",
  formats: "PNG, JPEG, WebP, GIF ya da BMP",

  // Why a picture could not be opened.
  readError: (reason: PhotoReadError): string => {
    switch (reason) {
      case "empty":
        return "Bu dosya boş.";
      case "file_too_big":
        return "Görsel çok büyük (32 MB'tan fazla). Daha küçük bir görsel seç.";
      case "not_an_image":
        return "Bu dosya açılabilen bir görsel değil. PNG, JPEG, WebP, GIF ya da BMP seç.";
      case "too_many_pixels":
        return "Görsel çok büyük (100 megapikselden fazla). Daha küçük bir görsel seç.";
      case "too_small":
        return "Görsel çok küçük. En az 32×32 piksellik bir görsel seç.";
      case "unreadable":
        return "Görsel okunamadı. Dosya bozuk olabilir.";
    }
  },
  // Why a cropped picture could not be prepared.
  encodeError: (reason: PhotoEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "Görsel yeterince küçültülemedi. Başka bir tane dene.";
      case "unsupported":
        return "Bu cihaz görseli hazırlayamadı.";
      case "aborted":
        return "Görselin hazırlanması iptal edildi.";
    }
  },

  // The profile photo (Settings > Profile and onboarding).
  profileLabel: "Profil fotoğrafı",
  profileHint:
    "Arkadaşların ve Space'lerindeki kişiler görür. Kare kırpılıp küçültülür.",
  profileOptionalHint: "İsteğe bağlı. Arkadaşların ve Space'lerindeki kişiler görür.",
  choose: "Fotoğraf seç",
  change: "Fotoğrafı değiştir",
  changeShort: "Değiştir",
  removeShort: "Kaldır",
  remove: "Fotoğrafı kaldır",
  profileCropTitle: "Fotoğrafını kırp",
  profileUse: "Fotoğrafı kullan",
  profileSaved: "Fotoğraf kaydedildi.",
  profileReady: "Fotoğraf hazır. Profilinle birlikte kaydedilir.",
  profileRemoved: "Fotoğraf kaldırıldı.",
  profileRemoveTitle: "Profil fotoğrafın kaldırılsın mı?",
  profileRemoveDetail:
    "Arkadaşların ve Space'lerindeki kişiler onun yerine baş harflerini görür. İstediğin zaman yeniden ekleyebilirsin.",
  profileRemoveConfirm: "Fotoğrafı kaldır",
  profileOffline:
    "Çevrimdışısın. Fotoğraf bu cihazda saklanır; çevrimiçi olunca paylaşılır.",
  profileChangedElsewhere:
    "Profilin başka bir cihazda değişti. Fotoğrafı değiştirmeden önce formu sıfırla.",
  profileBusy: "Profilin kaydediliyor. Birazdan tekrar dene.",

  // What a failed save of the profile photo says: the backend's `update_profile` codes.
  saveError: (code: string | null): string => commandErrorMessage("tr", code, "photos.saveError"),

  // The Space icon editor.
  spaceHint: "Space'teki herkes görür. Bir görsel seç; kare kırpılır.",
  spaceCropTitle: "Space simgesini kırp",
  spaceUse: "Simge olarak kullan",
  spaceRemoved: "Simge kaldırıldı.",
  spaceSaved: "Simge kaydedildi.",
  spaceLoading: "Simge diğer üyelerden alınıyor…",
  spaceFailed: "Simge henüz alınamadı. Tekrar deneniyor…",
  spaceOffline:
    "Çevrimdışısın. Simge bu cihazda saklanır; çevrimiçi olunca paylaşılır.",
  spaceChangedNotice:
    "Bu arada Space'in simgesi değişti. Seninkini kullanırsan herkes için yenisinin yerine geçer.",
  spaceReplaceTitle: "Space'in yeni simgesi değiştirilsin mi?",
  spaceReplaceDetail:
    "Bu arada biri simgeyi değiştirdi. Seninkini kullanırsan Space'teki herkes için onunkinin yerine geçer.",
  spaceReplaceConfirm: "Simgeyi değiştir",
  spaceNotAllowed: "Bu Space'in simgesini değiştiremezsin.",
  spaceGone: "Bu Space artık yok.",
};
