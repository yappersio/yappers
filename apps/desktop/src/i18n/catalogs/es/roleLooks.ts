// The look of a Space role (test round 1, T10): its colour, its badge and its own group in the
// member list -- what the role form asks and what a name that wears them says. The role form's
// name, permissions and typed refusals stay in `scopedSpaces`.

export const roleLooksMessages = {
  // The role form's look fields.
  colorLabel: "Color",
  colorDescription:
    "Los nombres con este rol toman este color, ajustado si cuesta leerlo.",
  colorNone: "Sin color",
  colorCustomLabel: "Color personalizado",
  colorCustomPlaceholder: "#3498DB",
  colorInvalid: "Introduce un color como #3498DB.",
  /** The palette's swatches, by the ids of `ROLE_COLOR_PALETTE`. */
  colorName: (id: string): string => {
    switch (id) {
      case "teal":
        return "Verde azulado";
      case "green":
        return "Verde";
      case "blue":
        return "Azul";
      case "purple":
        return "Morado";
      case "pink":
        return "Rosa";
      case "yellow":
        return "Amarillo";
      case "orange":
        return "Naranja";
      case "red":
        return "Rojo";
      case "deepTeal":
        return "Verde azulado oscuro";
      case "deepGreen":
        return "Verde oscuro";
      case "deepBlue":
        return "Azul oscuro";
      case "deepPurple":
        return "Morado oscuro";
      case "deepPink":
        return "Rosa oscuro";
      case "gold":
        return "Dorado";
      case "deepOrange":
        return "Naranja oscuro";
      case "deepRed":
        return "Rojo oscuro";
      default:
        return "Color";
    }
  },
  badgeLabel: "Insignia",
  badgeDescription: "Un pequeño icono junto a sus nombres.",
  badgeNone: "Sin insignia",
  badgeChoose: "Elegir insignia",
  badgeChange: "Cambiar insignia",
  badgeRemove: "Quitar insignia",
  badgeMissing: "Esta insignia ya no está. Elige otra o quítala.",
  hoistLabel: "Mostrar a los miembros por separado",
  hoistDescription: "Las personas con este rol tienen su propio grupo en la lista de miembros.",
  previewLabel: "Vista previa",
  previewAdjusted: "Se ajustó un poco en este aspecto para que siga siendo legible.",

  // The role list.
  hoistedTag: "Grupo propio",

  // A role that changed under an open form.
  roleDeletedTitle: "Este rol se eliminó",
  roleDeletedDetail: "Alguien lo eliminó mientras editabas.",
  roleChangedTitle: "Este rol cambió en otro sitio",
  roleChangedDetail: "Guardar reemplaza esos cambios con lo que ves aquí.",
} as const;
