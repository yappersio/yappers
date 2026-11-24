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
    "Fotoausschnitt. Ziehe, um das Bild zu verschieben, oder nutze die Pfeiltasten. Mit Scrollen, dem Regler oder den Plus- und Minustasten zoomst du.",
  cropHelp: "Ziehe, um das Bild zu verschieben. Scrolle oder nutze den Regler zum Zoomen.",
  zoom: "Zoom",
  zoomValue: (value: number) => `${Math.round(value * 100)}%`,
  opening: "Das Bild wird geöffnet…",
  chooseAnother: "Anderes Bild wählen",
  formats: "PNG, JPEG, WebP, GIF oder BMP",

  // Why a picture could not be opened.
  readError: (reason: PhotoReadError): string => {
    switch (reason) {
      case "empty":
        return "Diese Datei ist leer.";
      case "file_too_big":
        return "Dieses Bild ist zu groß zum Öffnen (über 32 MB). Wähle ein kleineres.";
      case "not_an_image":
        return "Yappers kann diese Datei nicht öffnen. Wähle ein PNG, JPEG, WebP, GIF oder BMP.";
      case "too_many_pixels":
        return "Dieses Bild ist zu groß zum Öffnen (über 100 Megapixel). Wähle ein kleineres.";
      case "too_small":
        return "Dieses Bild ist zu klein. Wähle eines, das mindestens 32 Pixel breit und hoch ist.";
      case "unreadable":
        return "Dieses Bild konnte nicht gelesen werden. Die Datei ist möglicherweise beschädigt.";
    }
  },
  // Why a cropped picture could not be prepared.
  encodeError: (reason: PhotoEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "Dieses Bild konnte nicht klein genug gemacht werden. Versuche ein anderes.";
      case "unsupported":
        return "Dieses Gerät konnte das Bild nicht in einem unterstützten Format vorbereiten.";
      case "aborted":
        return "Das Vorbereiten des Bildes wurde abgebrochen.";
    }
  },

  // The profile photo (Settings > Profile and onboarding).
  profileLabel: "Profilfoto",
  profileHint:
    "Freunde und Space-Mitglieder sehen es.",
  profileOptionalHint: "Optional. Freunde und die Personen in deinen Spaces sehen es.",
  choose: "Foto auswählen",
  change: "Foto ändern",
  changeShort: "Ändern",
  removeShort: "Entfernen",
  remove: "Foto entfernen",
  profileCropTitle: "Foto zuschneiden",
  profileUse: "Foto verwenden",
  profileSaved: "Foto gespeichert.",
  profileReady: "Foto bereit. Es wird mit deinem Profil gespeichert.",
  profileRemoved: "Foto entfernt.",
  profileRemoveTitle: "Dein Profilfoto entfernen?",
  profileRemoveDetail:
    "Andere sehen stattdessen deine Initialen.",
  profileRemoveConfirm: "Foto entfernen",
  profileOffline:
    "Du bist offline. Das Foto wird geteilt, wenn du zurück bist.",
  profileChangedElsewhere:
    "Dein Profil wurde anderswo geändert. Setze das Formular zuerst zurück.",
  profileBusy: "Dein Profil wird gespeichert. Ändere das Foto gleich noch einmal.",

  // What a failed save of the profile photo says: the backend's `update_profile` codes.
  saveError: (code: string | null): string => commandErrorMessage("de", code, "photos.saveError"),

  // The Space icon editor.
  spaceHint: "Alle im Space sehen es. Wähle ein beliebiges Bild; es wird quadratisch zugeschnitten.",
  spaceCropTitle: "Space-Symbol zuschneiden",
  spaceUse: "Als Symbol verwenden",
  spaceRemoved: "Symbol entfernt.",
  spaceSaved: "Symbol gespeichert.",
  spaceLoading: "Symbol wird von anderen Mitgliedern geladen…",
  spaceFailed: "Das Symbol konnte noch nicht geladen werden. Neuer Versuch…",
  spaceOffline:
    "Du bist offline. Das Symbol wird geteilt, wenn du zurück bist.",
  spaceChangedNotice:
    "Das Symbol wurde gerade geändert. Deines ersetzt es für alle.",
  spaceReplaceTitle: "Das neue Symbol ersetzen?",
  spaceReplaceDetail:
    "Jemand hat es gerade geändert. Deines ersetzt seins für alle.",
  spaceReplaceConfirm: "Symbol ersetzen",
} as const;
