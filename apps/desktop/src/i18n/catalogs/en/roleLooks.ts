// The look of a Space role (test round 1, T10): its colour, its badge and its own group in the
// member list -- what the role form asks and what a name that wears them says. The role form's
// name, permissions and typed refusals stay in `scopedSpaces`.

export const roleLooksMessages = {
  // The role form's look fields.
  colorLabel: "Colour",
  colorDescription:
    "Names of people with this role take this colour. It shifts a little where it would be hard to read.",
  colorNone: "No colour",
  colorCustomLabel: "Custom colour",
  colorCustomPlaceholder: "#3498DB",
  colorInvalid: "Enter a colour like #3498DB.",
  /** The palette's swatches, by the ids of `ROLE_COLOR_PALETTE`. */
  colorName: (id: string): string => {
    switch (id) {
      case "teal":
        return "Teal";
      case "green":
        return "Green";
      case "blue":
        return "Blue";
      case "purple":
        return "Purple";
      case "pink":
        return "Pink";
      case "yellow":
        return "Yellow";
      case "orange":
        return "Orange";
      case "red":
        return "Red";
      case "deepTeal":
        return "Deep teal";
      case "deepGreen":
        return "Deep green";
      case "deepBlue":
        return "Deep blue";
      case "deepPurple":
        return "Deep purple";
      case "deepPink":
        return "Deep pink";
      case "gold":
        return "Gold";
      case "deepOrange":
        return "Deep orange";
      case "deepRed":
        return "Deep red";
      default:
        return "Colour";
    }
  },
  badgeLabel: "Badge",
  badgeDescription: "A small icon beside their names. Hover it to see which role it belongs to.",
  badgeNone: "No badge",
  badgeChoose: "Choose badge",
  badgeChange: "Change badge",
  badgeRemove: "Remove badge",
  badgeMissing: "This badge isn't in the icon library any more. Pick another one or remove it.",
  hoistLabel: "Show members separately",
  hoistDescription: "People with this role get a group of their own in the member list.",
  previewLabel: "Preview",
  previewAdjusted: "Adjusted a little in this look so it stays readable.",

  // The role list.
  hoistedTag: "Shown separately",

  // A role that changed under an open form.
  roleDeletedTitle: "This role was deleted",
  roleDeletedDetail: "Someone deleted it while you were editing, so there is nothing left to save.",
  roleChangedTitle: "This role changed elsewhere",
  roleChangedDetail: "Saving replaces those changes with what you see here.",
} as const;
