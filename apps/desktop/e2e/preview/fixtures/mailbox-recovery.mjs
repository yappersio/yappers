// Declarative Ready-account fixtures for the usable-local restore boundary.
// Native/App tests establish authority and retry ownership; these worlds show
// the corresponding public snapshot DTO without simulating restore authority.
export const MAILBOX_RECOVERY_SCENARIOS = {
  "restore-local-retrying": "Usable local account with incomplete hosted mailbox recovery and a live retry child",
  "restore-local-paused": "Usable local account with incomplete hosted mailbox recovery and no live retry child",
};

export function mailboxRecoveryFieldsFor(scenario) {
  if (scenario === "restore-local-retrying") return { mailboxRecovery: { retrying: true } };
  if (scenario === "restore-local-paused") return { mailboxRecovery: { retrying: false } };
  return {};
}
