// Turkish catalog mirror of ../en/photos.ts (see that file's own doc).

import type { PhotoEncodeFailure } from "../../../shared/ui/photo/photoEncoding";
import type { PhotoReadError } from "../../../shared/ui/photo/photoSource";
import type { MessageCatalog } from "../../types";

import { platformVaultErrorMessage } from "./feedback";

export const photosMessages: MessageCatalog["photos"] = {
  // The crop dialog.
  cropStageLabel:
    "Fotoğraf kırpma. Resmi taşımak için sürükle ya da ok tuşlarını kullan. Kaydırma, çubuk ya da artı ve eksi tuşları yakınlaştırır.",
  cropHelp: "Resmi taşımak için sürükle. Yakınlaştırmak için kaydır ya da çubuğu kullan.",
  zoom: "Yakınlaştırma",
  zoomValue: (value: number) => `%${Math.round(value * 100)}`,
  opening: "Resim açılıyor…",
  chooseAnother: "Başka bir resim seç",
  formats: "PNG, JPEG, WebP, GIF veya BMP",

  // Why a picture could not be opened.
  readError: (reason: PhotoReadError): string => {
    switch (reason) {
      case "empty":
        return "Bu dosya boş.";
      case "file_too_big":
        return "Bu resim açılamayacak kadar büyük (32 MB'ı aşıyor). Daha küçük bir resim seç.";
      case "not_an_image":
        return "Bu dosya Yappers'ın açabileceği bir resim değil. PNG, JPEG, WebP, GIF veya BMP seç.";
      case "too_many_pixels":
        return "Bu resim açılamayacak kadar büyük (100 megapikseli aşıyor). Daha küçük bir resim seç.";
      case "too_small":
        return "Bu resim çok küçük. En az 32 piksel genişliğinde ve yüksekliğinde bir resim seç.";
      case "unreadable":
        return "Bu resim okunamadı. Dosya bozuk olabilir.";
    }
  },
  // Why a cropped picture could not be prepared.
  encodeError: (reason: PhotoEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "Bu resim yeterince küçültülemedi. Başka bir tane dene.";
      case "unsupported":
        return "Bu cihaz resmi desteklenen bir biçimde hazırlayamadı.";
      case "aborted":
        return "Resmin hazırlanması iptal edildi.";
    }
  },

  // The profile photo (Settings > Profile and onboarding).
  profileLabel: "Profil fotoğrafı",
  profileHint:
    "Arkadaşların ve Space'lerindeki kişiler görür. Gönderilmeden önce kare kırpılır ve küçültülür.",
  profileOptionalHint: "İsteğe bağlı. Arkadaşların ve Space'lerindeki kişiler görür.",
  choose: "Fotoğraf seç",
  change: "Fotoğrafı değiştir",
  remove: "Fotoğrafı kaldır",
  profileCropTitle: "Fotoğrafını kırp",
  profileUse: "Fotoğrafı kullan",
  profileSaved: "Fotoğraf kaydedildi.",
  profileReady: "Fotoğraf hazır. Profilinle birlikte kaydedilir.",
  profileRemoved: "Fotoğraf kaldırıldı.",
  profileRemoveTitle: "Profil fotoğrafın kaldırılsın mı?",
  profileRemoveDetail:
    "Arkadaşların ve Space'lerindeki kişiler bunun yerine baş harflerini görür. Fotoğrafı istediğin zaman yeniden ekleyebilirsin.",
  profileRemoveConfirm: "Fotoğrafı kaldır",
  profileOffline:
    "Çevrimdışısın. Fotoğraf bu cihazda saklanır ve tekrar çevrimiçi olunca diğer kişilere ulaşır.",
  profileChangedElsewhere:
    "Profilin başka bir cihazda değişti. Fotoğrafı değiştirmeden önce formu sıfırlayıp yeni halini gör.",
  profileBusy: "Profilin kaydediliyor. Birazdan fotoğrafı yeniden değiştir.",

  // What a failed save of the profile photo says: the backend's `update_profile` codes.
  saveError: (code: string | null): string => {
    switch (code) {
      case "profile_avatar_empty":
        return "Bu fotoğraf boş. Başka bir resim dene.";
      case "profile_avatar_too_large":
        return "Bu fotoğraf çok büyük. Başka bir resim dene.";
      case "profile_avatar_unsupported_type":
        return "Profil fotoğrafları PNG, WebP veya JPEG olmalı.";
      case "profile_avatar_animated":
        return "Hareketli resimler profil fotoğrafı olamaz. Sabit bir resim seç.";
      case "profile_avatar_dimensions":
        return "Bu fotoğrafın boyutu uygun değil (en fazla 512 × 512 piksel).";
      case "profile_avatar_malformed":
        return "Bu fotoğraf bozuk görünüyor. Başka bir resim dene.";
      case "profile_avatar_unavailable":
        return "Fotoğraf şu an bu cihazdan okunamadı. Biraz sonra yeniden dene.";
      case "profile_refresh_pending":
        return "Fotoğraf kaydedildi. Yerel görünüm henüz yenilenmedi.";
      default:
        return (code === null ? null : platformVaultErrorMessage(code)) ?? "Fotoğraf kaydedilemedi.";
    }
  },

  // The Space icon editor.
  spaceHint: "Space'teki herkes görür. İstediğin resmi seç; kare kırpılır.",
  spaceCropTitle: "Space simgesini kırp",
  spaceUse: "Simge olarak kullan",
  spaceRemoved: "Simge kaldırıldı.",
  spaceSaved: "Simge kaydedildi.",
  spaceLoading: "Simge diğer üyelerden getiriliyor…",
  spaceFailed: "Simge henüz getirilemedi. Yeniden deneniyor…",
  spaceOffline:
    "Çevrimdışısın. Simge bu cihazda saklanır ve tekrar çevrimiçi olunca diğer üyelere ulaşır.",
  spaceChangedNotice:
    "Sen seçerken bu Space'in simgesi değişti. Seninkini kullanırsan yenisinin yerine herkes için seninki geçer.",
  spaceReplaceTitle: "Space'in yeni simgesi değiştirilsin mi?",
  spaceReplaceDetail:
    "Sen seçerken biri simgeyi değiştirdi. Seninkini kullanırsan Space'teki herkes için onunkinin yerine geçer.",
  spaceReplaceConfirm: "Simgeyi değiştir",
  spaceNotAllowed: "Bu Space'in simgesini (artık) değiştiremezsin.",
  spaceGone: "Bu Space artık kullanılamıyor.",
};
