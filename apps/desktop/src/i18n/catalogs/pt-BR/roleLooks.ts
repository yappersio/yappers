// The look of a Space role (test round 1, T10): its colour, its badge and its own group in the
// member list -- what the role form asks and what a name that wears them says. The role form's
// name, permissions and typed refusals stay in `scopedSpaces`.

export const roleLooksMessages = {
  // The role form's look fields.
  colorLabel: "Cor",
  colorDescription:
    "Nomes com este cargo usam esta cor, ajustada se for difícil de ler.",
  colorNone: "Sem cor",
  colorCustomLabel: "Cor personalizada",
  colorCustomPlaceholder: "#3498DB",
  colorInvalid: "Digite uma cor como #3498DB.",
  /** The palette's swatches, by the ids of `ROLE_COLOR_PALETTE`. */
  colorName: (id: string): string => {
    switch (id) {
      case "teal":
        return "Verde-azulado";
      case "green":
        return "Verde";
      case "blue":
        return "Azul";
      case "purple":
        return "Roxo";
      case "pink":
        return "Rosa";
      case "yellow":
        return "Amarelo";
      case "orange":
        return "Laranja";
      case "red":
        return "Vermelho";
      case "deepTeal":
        return "Verde-azulado escuro";
      case "deepGreen":
        return "Verde escuro";
      case "deepBlue":
        return "Azul escuro";
      case "deepPurple":
        return "Roxo escuro";
      case "deepPink":
        return "Rosa escuro";
      case "gold":
        return "Dourado";
      case "deepOrange":
        return "Laranja escuro";
      case "deepRed":
        return "Vermelho escuro";
      default:
        return "Cor";
    }
  },
  badgeLabel: "Selo",
  badgeDescription: "Um pequeno ícone ao lado dos nomes.",
  badgeNone: "Sem selo",
  badgeChoose: "Escolher selo",
  badgeChange: "Mudar selo",
  badgeRemove: "Remover selo",
  badgeMissing: "Este selo não existe mais. Escolha outro ou remova.",
  hoistLabel: "Mostrar membros separadamente",
  hoistDescription: "Pessoas com este cargo ganham um grupo próprio na lista de membros.",
  previewLabel: "Prévia",
  previewAdjusted: "Ajustada um pouco neste visual para continuar legível.",

  // The role list.
  hoistedTag: "Grupo próprio",

  // A role that changed under an open form.
  roleDeletedTitle: "Este cargo foi excluído",
  roleDeletedDetail: "Alguém o excluiu enquanto você editava.",
  roleChangedTitle: "Este cargo mudou em outro lugar",
  roleChangedDetail: "Salvar substitui essas mudanças pelo que você vê aqui.",
} as const;
