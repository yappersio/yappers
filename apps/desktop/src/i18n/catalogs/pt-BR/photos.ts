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
    "Recorte da foto. Arraste para mover a imagem ou use as setas. Role, use o controle deslizante ou as teclas de mais e menos para aumentar o zoom.",
  cropHelp: "Arraste para mover a imagem. Role ou use o controle deslizante para o zoom.",
  zoom: "Zoom",
  zoomValue: (value: number) => `${Math.round(value * 100)}%`,
  opening: "Abrindo a imagem…",
  chooseAnother: "Escolher outra imagem",
  formats: "PNG, JPEG, WebP, GIF ou BMP",

  // Why a picture could not be opened.
  readError: (reason: PhotoReadError): string => {
    switch (reason) {
      case "empty":
        return "Esse arquivo está vazio.";
      case "file_too_big":
        return "Essa imagem é grande demais para abrir (mais de 32 MB). Escolha uma menor.";
      case "not_an_image":
        return "O Yappers não consegue abrir esse arquivo. Escolha um PNG, JPEG, WebP, GIF ou BMP.";
      case "too_many_pixels":
        return "Essa imagem é grande demais para abrir (mais de 100 megapixels). Escolha uma menor.";
      case "too_small":
        return "Essa imagem é pequena demais. Escolha uma com pelo menos 32 pixels de largura e altura.";
      case "unreadable":
        return "Não foi possível ler essa imagem. O arquivo pode estar danificado.";
    }
  },
  // Why a cropped picture could not be prepared.
  encodeError: (reason: PhotoEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "Não foi possível diminuir esta imagem o suficiente. Tente outra.";
      case "unsupported":
        return "Este dispositivo não conseguiu preparar a imagem em um formato compatível.";
      case "aborted":
        return "A preparação da imagem foi cancelada.";
    }
  },

  // The profile photo (Settings > Profile and onboarding).
  profileLabel: "Foto do perfil",
  profileHint:
    "Amigos e membros dos Spaces veem a foto.",
  profileOptionalHint: "Opcional. Amigos e as pessoas nos seus Spaces veem a foto.",
  choose: "Escolher foto",
  change: "Mudar foto",
  changeShort: "Mudar",
  removeShort: "Remover",
  remove: "Remover foto",
  profileCropTitle: "Recortar sua foto",
  profileUse: "Usar foto",
  profileSaved: "Foto salva.",
  profileReady: "Foto pronta. Ela é salva com seu perfil.",
  profileRemoved: "Foto removida.",
  profileRemoveTitle: "Remover sua foto do perfil?",
  profileRemoveDetail:
    "As pessoas veem suas iniciais em vez dela.",
  profileRemoveConfirm: "Remover foto",
  profileOffline:
    "Você está off-line. A foto é compartilhada quando você voltar.",
  profileChangedElsewhere:
    "Seu perfil mudou em outro lugar. Redefina o formulário primeiro.",
  profileBusy: "Seu perfil está sendo salvo. Mude a foto de novo em um instante.",

  // What a failed save of the profile photo says: the backend's `update_profile` codes.
  saveError: (code: string | null): string => commandErrorMessage("pt-BR", code, "photos.saveError"),

  // The Space icon editor.
  spaceHint: "Todos no Space veem o ícone. Escolha qualquer imagem; ela é recortada em quadrado.",
  spaceCropTitle: "Recortar o ícone do Space",
  spaceUse: "Usar como ícone",
  spaceRemoved: "Ícone removido.",
  spaceSaved: "Ícone salvo.",
  spaceLoading: "Buscando o ícone dos outros membros…",
  spaceFailed: "Ainda não foi possível buscar o ícone. Tentando de novo…",
  spaceOffline:
    "Você está off-line. O ícone é compartilhado quando você voltar.",
  spaceChangedNotice:
    "O ícone acabou de mudar. Usar o seu substitui o das outras pessoas.",
  spaceReplaceTitle: "Substituir o novo ícone?",
  spaceReplaceDetail:
    "Alguém acabou de mudá-lo. O seu substitui o dessa pessoa para todos.",
  spaceReplaceConfirm: "Substituir ícone",
} as const;
