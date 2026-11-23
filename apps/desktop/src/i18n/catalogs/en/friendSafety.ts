export const friendSafetyMessages = {
  verify: "Verify safety words",
  title: "Safety words",
  tipLabel: "What safety words check",
  tip: (name: string) =>
    `Compare both rows of six words with ${name}. If they match, nobody swapped their account key.`,
  yourWords: "Your words",
  friendWords: (name: string) => `${name}'s words`,
  intro: (name: string) =>
    `Compare both rows with ${name} in person or on a call. If they match, nobody is in the middle.`,
  match: "They match — mark as verified",
  mismatch: "They don't match",
  mismatchTitle: "Don't trust this chat yet",
  mismatchBody:
    "The words don't match. Someone may have swapped their account key. Check how you got their code, and remove the friend if you're not sure.",
  close: "Close",
  verified: "Verified",
  verifiedBody: "These words matched. You can check them again any time.",
  removeVerification: "Remove verification",
  loading: "Reading the safety words…",
  loadFailed: "The safety words couldn't be read.",
  saveFailed: "That change wasn't saved.",
} as const;
