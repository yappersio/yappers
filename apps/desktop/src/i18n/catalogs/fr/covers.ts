import type { CoverEncodeFailure } from "../../../features/scopedSpaces/coverEncoding";

export const coversMessages = {
  bannerLabel: "Bannière du Space",
  coverLabel: "Couverture",
  bannerHint: "Affichée à tous les membres en haut de la liste des canaux. Jusqu'à 1600 x 400 px, 400 Ko.",
  coverHint: "Affichée à tous les membres derrière l'en-tête du canal. Jusqu'à 1600 x 400 px, 400 Ko.",
  choose: "Choisir une image",
  replace: "Remplacer l'image",
  remove: "Retirer",
  save: "Enregistrer",
  saveFocal: "Enregistrer le point focal",
  cancel: "Annuler",
  opening: "Ouverture de l'image…",
  preparing: "Préparation de l'image…",
  saving: "Enregistrement…",
  saved: (banner: boolean): string => (banner ? "Bannière enregistrée." : "Couverture enregistrée."),
  removed: (banner: boolean): string => (banner ? "Bannière retirée." : "Couverture retirée."),
  removeTitle: (banner: boolean): string => (banner ? "Retirer la bannière du Space ?" : "Retirer la couverture du canal ?"),
  removeDetail: (banner: boolean): string => (banner ? "Tout le monde verra à la place l'icône du Space ou son visuel généré." : "L'en-tête du canal s'affichera sans image."),
  removeConfirm: (banner: boolean): string => (banner ? "Retirer la bannière" : "Retirer la couverture"),
  loading: "Récupération de l'image depuis les autres membres…",
  failed: "L'image n'a pas encore pu être récupérée. Nouvelle tentative…",
  focalLabel: "Point focal",
  focalValue: (x: number, y: number): string => `Horizontal ${x} %, vertical ${y} %`,
  focalHelp: "Clique ou fais glisser sur l'image, ou utilise les flèches (Maj pour de petits pas), pour choisir la partie qui reste visible au recadrage.",
  encodeError: (reason: CoverEncodeFailure): string => {
    switch (reason) {
      case "too_large":
        return "Cette image n'a pas pu être assez réduite (400 Ko). Essaie-en une autre.";
      case "unsupported":
        return "Cet appareil n'a pas pu préparer l'image dans un format pris en charge.";
      case "aborted":
        return "La préparation de l'image a été annulée.";
    }
  },
} as const;
