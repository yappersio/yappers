// The look of a Space role (test round 1, T10): its colour, its badge and its own group in the
// member list -- what the role form asks and what a name that wears them says. The role form's
// name, permissions and typed refusals stay in `scopedSpaces`.

export const roleLooksMessages = {
  // The role form's look fields.
  colorLabel: "Farbe",
  colorDescription:
    "Namen mit dieser Rolle erhalten diese Farbe, angepasst, falls sie schwer zu lesen ist.",
  colorNone: "Keine Farbe",
  colorCustomLabel: "Eigene Farbe",
  colorCustomPlaceholder: "#3498DB",
  colorInvalid: "Gib eine Farbe wie #3498DB ein.",
  /** The palette's swatches, by the ids of `ROLE_COLOR_PALETTE`. */
  colorName: (id: string): string => {
    switch (id) {
      case "teal":
        return "Blaugrün";
      case "green":
        return "Grün";
      case "blue":
        return "Blau";
      case "purple":
        return "Violett";
      case "pink":
        return "Rosa";
      case "yellow":
        return "Gelb";
      case "orange":
        return "Orange";
      case "red":
        return "Rot";
      case "deepTeal":
        return "Dunkles Blaugrün";
      case "deepGreen":
        return "Dunkles Grün";
      case "deepBlue":
        return "Dunkles Blau";
      case "deepPurple":
        return "Dunkles Violett";
      case "deepPink":
        return "Dunkles Rosa";
      case "gold":
        return "Gold";
      case "deepOrange":
        return "Dunkles Orange";
      case "deepRed":
        return "Dunkles Rot";
      default:
        return "Farbe";
    }
  },
  badgeLabel: "Badge",
  badgeDescription: "Ein kleines Symbol neben den Namen.",
  badgeNone: "Kein Badge",
  badgeChoose: "Badge auswählen",
  badgeChange: "Badge ändern",
  badgeRemove: "Badge entfernen",
  badgeMissing: "Dieses Badge fehlt. Wähle ein anderes oder entferne es.",
  hoistLabel: "Mitglieder getrennt anzeigen",
  hoistDescription: "Personen mit dieser Rolle bekommen eine eigene Gruppe in der Mitgliederliste.",
  previewLabel: "Vorschau",
  previewAdjusted: "In diesem Look leicht angepasst, damit der Name lesbar bleibt.",

  // The role list.
  hoistedTag: "Eigene Gruppe",

  // A role that changed under an open form.
  roleDeletedTitle: "Diese Rolle wurde gelöscht",
  roleDeletedDetail: "Jemand hat sie gelöscht, während du sie bearbeitet hast.",
  roleChangedTitle: "Diese Rolle wurde anderswo geändert",
  roleChangedDetail: "Beim Speichern werden diese Änderungen durch das ersetzt, was du hier siehst.",
} as const;
