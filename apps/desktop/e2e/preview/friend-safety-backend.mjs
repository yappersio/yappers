// The friend safety words commands for the preview: the words are fixed for every friend, and
// the verified mark lives in memory so the dialog and chip behave as they do in the app.

const WORDS = ["nerve", "plug", "elephant", "nurse", "insect", "display"];

export function friendSafetyHandlers() {
  const verified = new Set();
  const status = (peerAccountId) => ({
    words: [...WORDS],
    verified: verified.has(peerAccountId),
  });
  return {
    friend_safety_words({ peerAccountId }) {
      return status(peerAccountId);
    },
    set_friend_safety_verified({ peerAccountId, verified: next }) {
      if (next) verified.add(peerAccountId);
      else verified.delete(peerAccountId);
      return status(peerAccountId);
    },
  };
}
