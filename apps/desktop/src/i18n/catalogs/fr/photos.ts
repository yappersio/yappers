import { commandErrorMessage } from "../../commandErrors";
// Catalog for profile photos and Space icons (test round 1, T9): the crop dialog both share, the
// profile photo controls in Settings and onboarding, the Space icon editor's extra lines, and the
// errors of opening, preparing and saving a picture. The Space icon's own labels stay in
// `scopedSpaces` (`setAvatar`, `removeAvatar`, `spaceAvatarLabel`).

import type { PhotoEncodeFailure } from "../../../shared/ui/photo/photoEncoding";
import type { PhotoReadError } from "../../../shared/ui/photo/photoSource";



export const photosMessages = {
  // The crop dialog.
  cropStageLabel:
    "Recadrage de la photo. Fais glisser pour déplacer l'image, ou utilise les flèches. La molette, le curseur ou les touches plus et moins zooment.",
  cropHelp: "Fais glisser pour déplacer l'image. Utilise la molette ou le curseur pour zoomer.",
  zoom: "Zoom",
  zoomValue: (value: number) => `${Math.round(value * 100)}%`,
  opening: "Ouverture de la photo…",
  chooseAnother: "Choisir une autre photo",
  formats: "PNG, JPEG, WebP, GIF ou BMP",

  // Why a picture could not be opened.
  readError: (reason: PhotoReadError): string => {
    switch (reason) {
      case "empty":
        return "Ce fichier est vide.";
      case "file_too_big":
        return "Cette photo est trop grande pour être ouverte (plus de 32 Mo). Choisis-en une plus petite.";
      case "not_an_image":
        return "Yappers ne peut pas ouvrir ce fichier. Choisis un PNG, JPEG, WebP, GIF ou BMP.";
      case "too_many_pixels":
        return "Cette photo est trop grande pour être ouverte (plus de 100 mégapixels). Choisis-en une plus petite.";
      case "too_small":
        return "Cette photo est trop petite. Choisis-en une d'au moins 32 pixels de large et de haut.";
      case "unreadable":
        return "Cette photo n'a pas pu être lue. Le fichier est peut-être endommagé.";
    }
  },
  // Why a cropped picture could not be prepared.
  encodeError: (reason: PhotoEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "Cette photo n'a pas pu être réduite assez. Essaie-en une autre.";
      case "unsupported":
        return "Cet appareil n'a pas pu préparer la photo dans un format pris en charge.";
      case "aborted":
        return "La préparation de la photo a été annulée.";
    }
  },

  // The profile photo (Settings > Profile and onboarding).
  profileLabel: "Photo de profil",
  profileHint:
    "Tes amis et les membres des Spaces la voient.",
  profileOptionalHint: "Facultatif. Tes amis et les personnes de tes Spaces la voient.",
  choose: "Choisir une photo",
  change: "Changer de photo",
  changeShort: "Changer",
  removeShort: "Retirer",
  remove: "Retirer la photo",
  profileCropTitle: "Recadre ta photo",
  profileUse: "Utiliser la photo",
  profileSaved: "Photo enregistrée.",
  profileReady: "Photo prête. Elle est enregistrée avec ton profil.",
  profileRemoved: "Photo retirée.",
  profileRemoveTitle: "Retirer ta photo de profil ?",
  profileRemoveDetail:
    "Les gens verront tes initiales à la place.",
  profileRemoveConfirm: "Retirer la photo",
  profileOffline:
    "Tu es hors ligne. La photo sera partagée à ton retour.",
  profileChangedElsewhere:
    "Ton profil a changé ailleurs. Réinitialise d'abord le formulaire.",
  profileBusy: "Ton profil est en cours d'enregistrement. Change la photo dans un instant.",

  // What a failed save of the profile photo says: the backend's `update_profile` codes.
  saveError: (code: string | null): string => commandErrorMessage("fr", code, "photos.saveError"),

  // The Space icon editor.
  spaceHint: "Tout le monde dans le Space la voit. Choisis n'importe quelle image ; elle est recadrée en carré.",
  spaceCropTitle: "Recadre l'icône du Space",
  spaceUse: "Utiliser comme icône",
  spaceRemoved: "Icône retirée.",
  spaceSaved: "Icône enregistrée.",
  spaceLoading: "Récupération de l'icône depuis les autres membres…",
  spaceFailed: "L'icône n'a pas encore pu être récupérée. Nouvelle tentative…",
  spaceOffline:
    "Tu es hors ligne. L'icône sera partagée à ton retour.",
  spaceChangedNotice:
    "L'icône vient de changer. La tienne la remplacera pour tout le monde.",
  spaceReplaceTitle: "Remplacer la nouvelle icône ?",
  spaceReplaceDetail:
    "Quelqu'un vient de la changer. La tienne remplacera la sienne pour tout le monde.",
  spaceReplaceConfirm: "Remplacer l'icône",
} as const;
