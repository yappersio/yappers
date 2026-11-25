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
    "Recorte de foto. Arrastra para mover la imagen o usa las teclas de flecha. Desplázate, usa el control deslizante o las teclas más y menos para acercar.",
  cropHelp: "Arrastra para mover la imagen. Desplázate o usa el control deslizante para acercar.",
  zoom: "Zoom",
  zoomValue: (value: number) => `${Math.round(value * 100)}%`,
  opening: "Abriendo la imagen…",
  chooseAnother: "Elegir otra imagen",
  formats: "PNG, JPEG, WebP, GIF o BMP",

  // Why a picture could not be opened.
  readError: (reason: PhotoReadError): string => {
    switch (reason) {
      case "empty":
        return "Ese archivo está vacío.";
      case "file_too_big":
        return "Esa imagen es demasiado grande para abrirla (más de 32 MB). Elige una más pequeña.";
      case "not_an_image":
        return "Yappers no puede abrir ese archivo. Elige un PNG, JPEG, WebP, GIF o BMP.";
      case "too_many_pixels":
        return "Esa imagen es demasiado grande para abrirla (más de 100 megapíxeles). Elige una más pequeña.";
      case "too_small":
        return "Esa imagen es demasiado pequeña. Elige una de al menos 32 píxeles de ancho y alto.";
      case "unreadable":
        return "No se pudo leer esa imagen. Puede que el archivo esté dañado.";
    }
  },
  // Why a cropped picture could not be prepared.
  encodeError: (reason: PhotoEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "No se pudo reducir lo suficiente esta imagen. Prueba con otra.";
      case "unsupported":
        return "Este dispositivo no pudo preparar la imagen en un formato compatible.";
      case "aborted":
        return "Se canceló la preparación de la imagen.";
    }
  },

  // The profile photo (Settings > Profile and onboarding).
  profileLabel: "Foto de perfil",
  profileHint:
    "La ven tus amigos y los miembros de tus Spaces.",
  profileOptionalHint: "Opcional. La ven tus amigos y las personas de tus Spaces.",
  choose: "Elegir foto",
  change: "Cambiar foto",
  changeShort: "Cambiar",
  removeShort: "Quitar",
  remove: "Quitar foto",
  profileCropTitle: "Recorta tu foto",
  profileUse: "Usar foto",
  profileSaved: "Foto guardada.",
  profileReady: "Foto lista. Se guarda con tu perfil.",
  profileRemoved: "Foto quitada.",
  profileRemoveTitle: "¿Quitar tu foto de perfil?",
  profileRemoveDetail:
    "En su lugar, la gente verá tus iniciales.",
  profileRemoveConfirm: "Quitar foto",
  profileOffline:
    "Estás sin conexión. La foto se comparte cuando vuelvas.",
  profileChangedElsewhere:
    "Tu perfil cambió en otro sitio. Restablece el formulario primero.",
  profileBusy: "Tu perfil se está guardando. Cambia la foto de nuevo en un momento.",

  // What a failed save of the profile photo says: the backend's `update_profile` codes.
  saveError: (code: string | null): string => commandErrorMessage("en", code, "photos.saveError"),

  // The Space icon editor.
  spaceHint: "Todos en el Space la ven. Elige cualquier imagen; se recorta en cuadrado.",
  spaceCropTitle: "Recorta el icono del Space",
  spaceUse: "Usar como icono",
  spaceRemoved: "Icono quitado.",
  spaceSaved: "Icono guardado.",
  spaceLoading: "Obteniendo el icono de otros miembros…",
  spaceFailed: "Aún no se pudo obtener el icono. Reintentando…",
  spaceOffline:
    "Estás sin conexión. El icono se comparte cuando vuelvas.",
  spaceChangedNotice:
    "El icono acaba de cambiar. Usar el tuyo lo reemplaza para todos.",
  spaceReplaceTitle: "¿Reemplazar el icono nuevo?",
  spaceReplaceDetail:
    "Alguien acaba de cambiarlo. El tuyo reemplaza el suyo para todos.",
  spaceReplaceConfirm: "Reemplazar icono",
} as const;
