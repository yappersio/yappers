// The look of a Space role (test round 1, T10): its colour, its badge and its own group in the
// member list -- what the role form asks and what a name that wears them says. The role form's
// name, permissions and typed refusals stay in `scopedSpaces`.

export const roleLooksMessages = {
  // The role form's look fields.
  colorLabel: "Couleur",
  colorDescription:
    "Les noms avec ce rôle prennent cette couleur, ajustée si elle est difficile à lire.",
  colorNone: "Aucune couleur",
  colorCustomLabel: "Couleur personnalisée",
  colorCustomPlaceholder: "#3498DB",
  colorInvalid: "Saisis une couleur comme #3498DB.",
  /** The palette's swatches, by the ids of `ROLE_COLOR_PALETTE`. */
  colorName: (id: string): string => {
    switch (id) {
      case "teal":
        return "Bleu sarcelle";
      case "green":
        return "Vert";
      case "blue":
        return "Bleu";
      case "purple":
        return "Violet";
      case "pink":
        return "Rose";
      case "yellow":
        return "Jaune";
      case "orange":
        return "Orange";
      case "red":
        return "Rouge";
      case "deepTeal":
        return "Sarcelle foncé";
      case "deepGreen":
        return "Vert foncé";
      case "deepBlue":
        return "Bleu foncé";
      case "deepPurple":
        return "Violet foncé";
      case "deepPink":
        return "Rose foncé";
      case "gold":
        return "Or";
      case "deepOrange":
        return "Orange foncé";
      case "deepRed":
        return "Rouge foncé";
      default:
        return "Couleur";
    }
  },
  badgeLabel: "Badge",
  badgeDescription: "Une petite icône à côté de leur nom.",
  badgeNone: "Aucun badge",
  badgeChoose: "Choisir un badge",
  badgeChange: "Changer de badge",
  badgeRemove: "Retirer le badge",
  badgeMissing: "Ce badge a disparu. Choisis-en un autre ou retire-le.",
  hoistLabel: "Afficher les membres séparément",
  hoistDescription: "Les personnes avec ce rôle ont leur propre groupe dans la liste des membres.",
  previewLabel: "Aperçu",
  previewAdjusted: "Un peu ajustée dans cette apparence pour rester lisible.",

  // The role list.
  hoistedTag: "Groupe à part",

  // A role that changed under an open form.
  roleDeletedTitle: "Ce rôle a été supprimé",
  roleDeletedDetail: "Quelqu'un l'a supprimé pendant que tu le modifiais.",
  roleChangedTitle: "Ce rôle a changé ailleurs",
  roleChangedDetail: "Enregistrer remplace ces changements par ce que tu vois ici.",
} as const;
