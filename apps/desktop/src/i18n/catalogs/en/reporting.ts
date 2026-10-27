export const reportingMessages = {
  report: "Report", reportSpace: "Report Space", reports: "Reports", received: "Report received", help: "Help moderators review this",
  reasons: ["Spam", "Harassment or hate", "Threats or violence", "Sexual content", "Child safety", "Impersonation", "Other"],
  reason: "Reason", note: "Note (optional)", include: "Include the reported message(s)", block: "Also block this person",
  email: "Also send to the Yappers team (abuse@yappers.io)",
  consent: "Shares the report ID, reason, note, account/Space/message IDs, Space name and message times. Message texts are excluded.",
  consentIncluded: "Shares the report ID, reason, note, account/Space/message IDs, Space name and message times, plus the previewed message texts.",
  ownMail: "E-mail is sent from your own mail account.", destination: (name: string) => `For ${name}'s moderators`, privateDestination: "Choose blocking or an e-mail draft for the Yappers team.",
  sent: "Report received by moderators", pending: "Saved; waiting for a moderator", blocked: "Person blocked", draft: "Open e-mail draft", copy: "Copy report", copied: "Report copied", copyFailed: "Could not copy report",
  composeFailed: "Use Copy report to send it from your mail app.", dismiss: "Dismiss", resolve: "Mark resolved", resolved: "Resolved", dismissed: "Dismissed", open: "Pending", empty: "No reports", more: "Load more", refresh: "Refresh", error: "Could not complete this action. Try again.",
  matches: "Matches the message", differs: "Differs from the message", notCheckable: "Not checkable", truncated: "Truncated", id: "Report ID", about: "Report abuse: abuse@yappers.io",
  messageDeleted: "Message deleted",
} as const;
