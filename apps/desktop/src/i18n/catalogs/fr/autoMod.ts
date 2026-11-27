// Règles AutoMod d'un Space (2026-11-27) : filtre de liens, limite de mentions et seuils de spam à
// côté du filtre de mots. L'application de chaque membre applique la même règle signée ; une
// application modifiée peut encore lire ce qui est retenu.

export const autoModMessages = {
  section: {
    title: "AutoMod",
    lead: "Retenez ou bloquez les liens, les mentions massives et le spam.",
    honesty: "AutoMod s'exécute sur l'appareil de chaque membre. Une application modifiée peut encore lire ce qui est retenu.",
    loading: "Chargement d'AutoMod",
    loadFailedTitle: "Impossible de charger AutoMod",
    noPermission: "Modifier AutoMod nécessite la permission Modérer les messages.",

    linkTitle: "Liens",
    linkLead: "Choisissez les liens qu'un message peut porter.",
    linkModeLabel: "Règle des liens",
    modes: {
      off: "Désactivée",
      blockAll: "Bloquer tous les liens",
      allow: "Autoriser seulement les domaines listés",
      block: "Bloquer les domaines listés",
    },
    linkActionLabel: "Quand un lien enfreint la règle",
    actions: {
      hold: "Retenir pour révision",
      block: "Bloquer",
    },
    domainsLabel: "Domaines autorisés ou bloqués",
    domainsHint: "example.com couvre aussi ses sous-domaines. Au plus 200.",
    domainsPlaceholder: "example.com",
    addDomain: "Ajouter un domaine",
    removeDomain: (domain: string): string => `Retirer ${domain}`,
    noDomains: "Aucun domaine listé.",
    domainProblem: "Saisissez un domaine, pas un lien avec un chemin.",
    linkExemptRoleLabel: "Exemption de liens",
    linkExemptRoleHint: "Les membres de ce rôle peuvent publier des liens librement.",
    noRole: "Aucun rôle",

    mentionTitle: "Mentions",
    mentionLead: "Limitez le nombre de personnes ou de rôles qu'un message nomme.",
    mentionLimitLabel: "Mentions maximum",
    mentionLimitHint: "0 désactive la règle. Au-delà, la permission Modérer les messages est requise.",
    mentionLimitUnit: "mentions",

    repeatTitle: "Texte répété",
    repeatLead: "Retenez le même texte publié encore et encore.",
    repeatCountLabel: "Copies",
    repeatCountHint: "La troisième copie et les suivantes attendent une révision.",
    repeatWindowLabel: "Dans",
    repeatWindowUnit: "secondes",

    rateTitle: "Débit de messages",
    rateLead: "Retenez les messages d'un membre au-delà du débit.",
    rateCountLabel: "Messages par 10 secondes",
    rateCountHint: "Les messages au-delà attendent une révision.",

    exemptTitle: "Exemptions",
    exemptLead: "Le propriétaire et les Admins sont toujours exemptés. Ajoutez des rôles ici.",
    exemptRolesLabel: "Rôles exemptés",
    exemptRolesHint: "Jusqu'à huit rôles.",
    noExemptRoles: "Aucun rôle supplémentaire.",

    save: "Enregistrer AutoMod",
    revert: "Annuler les changements",
    saved: "AutoMod enregistré.",
    nothingChanged: "Rien n'a changé.",
    saveFailed: "Impossible d'enregistrer AutoMod.",
    changedElsewhereTitle: "AutoMod modifié ailleurs",
    changedElsewhere: "Un autre modérateur a enregistré des changements. Rechargez pour les voir ; les vôtres seront perdus.",
    reload: "Recharger",
    limits: (domains: number, max: number, roles: number, maxRoles: number): string =>
      `${domains} domaines sur ${max}. ${roles} rôles exemptés sur ${maxRoles}.`,
  },
} as const;
