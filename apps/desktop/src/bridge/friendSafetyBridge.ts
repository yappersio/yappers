import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import { array, assertBoolean, exactKeys, record } from "./scopedValidation";

/** The words both accounts derive, and this device's local verified mark. */
export interface FriendSafetyWords {
  words: string[];
  verified: boolean;
}

/** The shared BIP39 list gives this many words to compare. */
export const FRIEND_SAFETY_WORD_COUNT = 6;

function parse(value: unknown): FriendSafetyWords {
  const status = record(value, "Friend safety words");
  exactKeys(status, ["words", "verified"], "Friend safety words");
  assertBoolean(status.verified, "Friend safety words verified");
  const words = array(status.words, "Friend safety words words");
  if (
    words.length !== FRIEND_SAFETY_WORD_COUNT ||
    !words.every((word) => typeof word === "string" && /^[a-z]{3,16}$/u.test(word))
  ) {
    throw new BridgeValidationError("Friend safety words are invalid");
  }
  return {
    words: words as string[],
    verified: status.verified === true,
  };
}

/** Reads the words for `peerAccountId` and whether this device marked them verified. */
export function getFriendSafetyWords(peerAccountId: string): Promise<FriendSafetyWords> {
  return invoke<unknown>("friend_safety_words", { peerAccountId }).then(parse);
}

/** Marks the friend verified, or removes the mark; answers with the stored status. */
export function setFriendSafetyVerified(
  peerAccountId: string,
  verified: boolean,
): Promise<FriendSafetyWords> {
  return invoke<unknown>("set_friend_safety_verified", { peerAccountId, verified }).then(parse);
}
