import { invoke } from "@tauri-apps/api/core";

import { BridgeValidationError } from "./commandErrors";
import { array, assertBoolean, exactKeys, record } from "./scopedValidation";

/** Each account's own words and the two rows this device shows for one friend. */
export interface FriendSafetyWords {
  /** This account's words; the friend sees them as this person's row. */
  ownWords: string[];
  /** The friend's words; this person sees them as the friend's row. */
  peerWords: string[];
  /** This device's local verified mark. */
  verified: boolean;
}

/** The shared BIP39 list gives this many words to each account's row. */
export const FRIEND_SAFETY_WORD_COUNT = 6;

function words(value: unknown, field: string): string[] {
  const entries = array(value, `Friend safety words ${field}`);
  if (
    entries.length !== FRIEND_SAFETY_WORD_COUNT ||
    !entries.every((word) => typeof word === "string" && /^[a-z]{3,16}$/u.test(word))
  ) {
    throw new BridgeValidationError(`Friend safety words ${field} are invalid`);
  }
  return entries as string[];
}

function parse(value: unknown): FriendSafetyWords {
  const status = record(value, "Friend safety words");
  exactKeys(status, ["ownWords", "peerWords", "verified"], "Friend safety words");
  assertBoolean(status.verified, "Friend safety words verified");
  return {
    ownWords: words(status.ownWords, "ownWords"),
    peerWords: words(status.peerWords, "peerWords"),
    verified: status.verified === true,
  };
}

/** Reads both rows for `peerAccountId` and whether this device marked them verified. */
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
