// A Space's AutoMod rules (2026-11-27): the link filter, mention limit and spam thresholds beside the
// word filter. Every member's app applies the same signed rule; a modified app can still read what
// is held.

export const autoModMessages = {
  section: {
    title: "AutoMod",
    lead: "Hold or block links, mass mentions and spam.",
    honesty: "AutoMod runs on every member's device. A modified app can still read held messages.",
    loading: "Loading AutoMod",
    loadFailedTitle: "Couldn't load AutoMod",
    noPermission: "Changing AutoMod needs the Moderate messages permission.",

    linkTitle: "Links",
    linkLead: "Choose which links a message may carry.",
    linkModeLabel: "Link rule",
    modes: {
      off: "Off",
      blockAll: "Block all links",
      allow: "Allow only listed domains",
      block: "Block listed domains",
    },
    linkActionLabel: "When a link breaks the rule",
    actions: {
      hold: "Hold for review",
      block: "Block",
    },
    domainsLabel: "Allowed or blocked domains",
    domainsHint: "example.com also covers its subdomains. At most 200.",
    domainsPlaceholder: "example.com",
    addDomain: "Add domain",
    removeDomain: (domain: string): string => `Remove ${domain}`,
    noDomains: "No domains listed.",
    domainProblem: "Type a domain, not a link with a path.",
    linkExemptRoleLabel: "Link exemption",
    linkExemptRoleHint: "Members of this role may post links freely.",
    noRole: "No role",

    mentionTitle: "Mentions",
    mentionLead: "Limit how many people or roles one message names.",
    mentionLimitLabel: "Most mentions",
    mentionLimitHint: "0 turns the rule off. More than the limit needs Moderate messages.",
    mentionLimitUnit: "mentions",

    repeatTitle: "Repeated text",
    repeatLead: "Hold the same text posted again and again.",
    repeatCountLabel: "Copies",
    repeatCountHint: "The third copy and later wait for review.",
    repeatWindowLabel: "Within",
    repeatWindowUnit: "seconds",

    rateTitle: "Message rate",
    rateLead: "Hold a member's messages over the rate.",
    rateCountLabel: "Messages per 10 seconds",
    rateCountHint: "The messages over this wait for review.",

    exemptTitle: "Exemptions",
    exemptLead: "The owner and Admins are always exempt. Add roles here.",
    exemptRolesLabel: "Exempt roles",
    exemptRolesHint: "Up to eight roles.",
    noExemptRoles: "No extra roles.",

    save: "Save AutoMod",
    revert: "Undo changes",
    saved: "AutoMod saved.",
    nothingChanged: "Nothing changed.",
    saveFailed: "Couldn't save AutoMod.",
    changedElsewhereTitle: "AutoMod changed elsewhere",
    changedElsewhere:
      "Another moderator saved changes. Reload to see them; yours will be lost.",
    reload: "Reload",
    limits: (domains: number, max: number, roles: number, maxRoles: number): string =>
      `${domains} of ${max} domains. ${roles} of ${maxRoles} exempt roles.`,
  },
} as const;
