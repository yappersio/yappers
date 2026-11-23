// The friend safety words commands for the preview: two fixed rows, and the verified mark in
// memory so the dialog and chip behave as they do in the app.

const OWN_WORDS = ["stadium", "meadow", "still", "insect", "flight", "doll"];
const PEER_WORDS = ["object", "box", "express", "clump", "wear", "grocery"];

export function friendSafetyHandlers() {
  const verified = new Set();
  const status = (peerAccountId) => ({
    ownWords: [...OWN_WORDS],
    peerWords: [...PEER_WORDS],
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
