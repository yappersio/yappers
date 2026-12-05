import { commandErrorMessage } from "../../commandErrors";
/**
 * How a message's text shows (test round 1, wave 4): the markup, links, mentions, Space invitation
 * cards, link embeds and the line a reply quotes, and the Settings > Privacy group that governs
 * links and previews.
 */
export const messageBodyMessages = {
  unknownChannelChip: "#salon-inconnu",
  unknownChannelLabel: "Un salon que tu ne peux pas voir",
  markup: {
    spoilerHidden: "Spoiler masqué. Appuie pour révéler.",
    codeLabel: (language: string | null) => (language === null ? "Code" : `Code, ${language}`),
    copyCode: "Copier le code",
    codeCopied: "Copié",
    codeCopyFailed: "Impossible de copier le code.",
  },

  // The question a link asks before it opens.
  link: {
    confirmTitle: "Ouvrir ce lien ?",
    confirmDescription: "Il s'ouvre dans ton navigateur. N'ouvre que les liens en lesquels tu as confiance.",
    confirmLabel: "Ouvrir le lien",
    openFailed: "Impossible d'ouvrir le lien.",
    asciiForm: (host: string) =>
      `Le nom utilise des lettres qui peuvent ressembler à d'autres. Les navigateurs le voient comme ${host}.`,
    credentials:
      "Le vrai site est la partie en gras après le « @ ».",
    trustLabel: (host: string) => `Faire confiance à ${host}`,
    trustDescription:
      "Les liens vers ce site s'ouvrent sans demander. Annule dans Réglages > Confidentialité.",
  },

  // A Space invitation link inside the text (the card under it says the rest).
  spaceLink: {
    label: "Lien d'invitation à un Space",
  },

  // The card under a message that holds a Space invitation link.
  invite: {
    title: "Invitation à un Space",
    sent: "Invitation envoyée",
    kind: (kind: "invite" | "join" | "code") =>
      kind === "invite" ? "Lien d'invitation personnel" : kind === "join" ? "Lien d'adhésion au Space" : "Lien avec code du Space",
    waiting: "Recherche de cette invitation…",
    members: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} membre` : `${count} membres`;
    },
    online: (count: number) => `${count} en ligne`,
    invitedBy: (name: string, kind: "invite" | "join" | "code") =>
      kind === "invite" ? `Invité par ${name}` : `Partagé par ${name}`,
    needsApproval: "L'adhésion nécessite une approbation",
    expires: (when: string) => `Expire ${when}`,
    join: "Rejoindre",
    open: "Ouvrir",
    retry: "Réessayer",
    loadPreview: "Charger l'aperçu",
    loadHint: "Lien privé. Charge son aperçu.",
    joinLabel: (name: string) => `Rejoindre ${name}`,
    openLabel: (name: string) => `Ouvrir ${name}`,
    member: "Tu es membre",
    states: {
      expired: "Expirée",
      revoked: "Révoquée",
      notForYou: "Pas pour toi",
      invalid: "Invalide",
      unreachable: "Injoignable",
      needsUpdate: "Nécessite une mise à jour",
    },
    details: {
      expired: "Cette invitation a expiré.",
      revoked: "Elle a été retirée.",
      notForYou: "Elle a été créée pour quelqu'un d'autre.",
      invalid: "Ce n'est pas un lien d'invitation valide.",
      unreachable: "Personne n'a pu être joint pour la vérifier.",
      needsUpdate: "L'appareil qui l'a partagée doit mettre à jour Yappers pour cela.",
    },
  },

  // Press-to-play YouTube and provider embeds, and the sender's link preview card.
  embed: {
    playVideo: "Lire la vidéo",
    loadPlayer: "Charger le lecteur Spotify",
    providerTitle: (provider: string) => `Lecteur ${provider}`,
    providerPlayer: (provider: string) => `Lecteur ${provider}`,
    twitchUnsupported: "Twitch ne peut pas être lu ici. Ouvre-le dans ton navigateur.",
    spotifyManualPlay: "Spotify demande d'appuyer sur Lecture dans son lecteur après le chargement.",
    stopVideo: "Arrêter",
    openInBrowser: "Ouvrir dans le navigateur",
    openLink: (title: string) => `Ouvrir ${title}`,
  },

  // The line above a reply.
  reply: {
    deleted: "Le message d'origine a été supprimé",
    missing: "Message d'origine indisponible",
    attachment: "Pièce jointe",
    noText: "Message",
    quoteLabel: (author: string, excerpt: string) =>
      `Réponse à ${author} : ${excerpt}. Aller au message.`,
    jumpFurther: "Ce message est plus loin.",
    keepLoading: "Continuer le chargement",
    jumpMissing: "Ce message n'est plus ici.",
    jumpFailed: "Impossible d'ouvrir ce message.",
    retry: "Réessayer",
  },

  // Settings > Privacy: link previews and the sites whose links open without asking.
  settings: {
    groupTitle: "Aperçus des liens",
    groupDescription: "Les aperçus des liens que tu envoies et reçois.",
    previews: "Utiliser les aperçus des liens",
    previewsDescription: "Les liens que tu envoies reçoivent un aperçu créé via les serveurs de Yappers : le site voit le serveur, jamais ton adresse. Le serveur voit le lien quand tu l'envoies. Les lecteurs ne contactent jamais le site. Tu vois aussi les aperçus envoyés par les autres.",
    previewsPrivate: "En mode privé, aucun aperçu n'est créé pour tes liens. Tu vois toujours ceux des autres.",
    previewsUnavailable: "Impossible de lire les réglages des aperçus de liens.",
    previewsSaveFailed: (code: string): string => commandErrorMessage("fr", code),
    trustedTitle: "Sites de confiance",
    trustedDescription: "Les liens vers ces sites s'ouvrent sans demander.",
    trustedEmpty: "Aucun site de confiance pour l'instant. Choisis « Faire confiance » quand un lien propose de s'ouvrir.",
    untrust: (host: string) => `Ne plus faire confiance à ${host}`,
    untrustConfirmTitle: (host: string) => `Ne plus faire confiance à ${host} ?`,
    untrustConfirmDescription: "Les liens vers ce site demanderont avant de s'ouvrir sur cet appareil.",
    untrustConfirmAction: "Ne plus faire confiance",
  },
} as const;
