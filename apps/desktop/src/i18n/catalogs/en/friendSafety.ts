export const friendSafetyMessages = {
  verify: "Verify safety words",
  title: "Safety words",
  tipLabel: "What safety words check",
  tip: (name: string) =>
    `Compare both rows of six words with ${name}. If they match, nobody swapped their account key.`,
  yourWords: "Your words",
  friendWords: (name: string) => `${name}'s words`,
  intro: (name: string) =>
    `This optional check helps confirm you’re talking to ${name} on their device and nobody is intercepting your messages. Compare both rows once in person or on a voice or video call. Never use this chat. Once you verify a match, we’ll warn you if their key changes.`,
  match: "They match, mark as verified",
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
