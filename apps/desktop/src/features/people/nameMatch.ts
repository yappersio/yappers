// Names that read the same (decision, 2026-10-24: "an impersonator may use a friend's exact name
// without being that friend"). A display name is a person's own words, so two accounts may carry
// the same one, or one that only looks the same: other letter case, Turkish dotted and dotless i,
// accents, invisible, tag or direction marks, extra spaces, a 0 for an O, "rn" for "m", a Cyrillic
// a (U+0430) for a Latin one. `nameSkeletons` folds all of that away, and the indexes below look a
// skeleton up in one step. Every index is built once per list (the snapshot's contacts, a Space's
// loaded members) and shared, so a timeline asks once per author and never walks a list per
// message. Pure.

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";

/**
 * Invisible and direction-changing characters: zero-width marks, joiners, bidi embeddings and
 * isolates, variation selectors and tag characters.
 */
const INVISIBLE =
  /[\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b-\u200f\u202a-\u202e\u2060-\u206f\u3164\ufe00-\ufe0f\ufeff\uffa0\u{e0000}-\u{e007f}]/gu;

/**
 * Characters drawn like another, after case folding: what a look-alike swaps in. A dotted i keeps
 * its dot and stays an i; the strokes without one (l, 1, |, a capital I read as one) are one class.
 */
const CONFUSABLES: Readonly<Record<string, string>> = {
  // Latin strokes and rings.
  "0": "o",
  "1": "l",
  "|": "l",
  // Cyrillic.
  "\u0430": "a",
  "\u0432": "b",
  "\u0435": "e",
  "\u0456": "i",
  "\u0458": "j",
  "\u043a": "k",
  "\u043c": "m",
  "\u043d": "h",
  "\u043e": "o",
  "\u0440": "p",
  "\u0441": "c",
  "\u0442": "t",
  "\u0443": "y",
  "\u0445": "x",
  "\u0455": "s",
  "\u0501": "d",
  "\u04bb": "h",
  "\u04cf": "l",
  // Greek.
  "\u03b1": "a",
  "\u03b5": "e",
  "\u03b9": "i",
  "\u03ba": "k",
  "\u03bd": "v",
  "\u03bf": "o",
  "\u03c1": "p",
  "\u03c4": "t",
  "\u03c5": "u",
  "\u03c7": "x",
};

function fold(name: string): string {
  const folded = name.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "");
  let skeleton = "";
  for (const character of folded) skeleton += CONFUSABLES[character] ?? character;
  return skeleton.replace(/\s+/gu, " ").trim();
}

/**
 * The forms a name may read as, for two look-alike names to share one: a capital I reads as an i
 * (ISMAIL, ismail) and as an l (Ian, lan), so a name with one has two. Empty for a name with no
 * visible letters.
 */
export function nameSkeletons(name: string): readonly string[] {
  const clean = name
    .normalize("NFKC")
    .replace(INVISIBLE, "")
    // Turkish i: a dotted capital and a dotless small i read as i.
    .replace(/[\u0130\u0131]/gu, "i")
    // Small-letter pairs drawn like one small letter ("rn" and "m", "vv" and "w", "cl" and "d"),
    // read before any case folding: a capital pair ("Cl", "RN") never fools the eye.
    .replace(/rn|vv|cl/gu, (pair) => (pair === "rn" ? "m" : pair === "vv" ? "w" : "d"));
  const forms = clean.includes("I")
    ? [fold(clean.replace(/I/gu, "i")), fold(clean.replace(/I/gu, "l"))]
    : [fold(clean)];
  return [...new Set(forms)].filter((form) => form.length > 0);
}

/** A name in its first form: what the reader would read it as. Empty for a name with no letters. */
export function nameSkeleton(name: string): string {
  return nameSkeletons(name)[0] ?? "";
}

/**
 * Whether a friend's name tells one person from another well enough to mark a stranger who shares
 * it in a timeline or a member list: two words or more ("Lina Haddad", not "Ali"). A decision
 * about an account warns of any shared name.
 */
export function distinctiveName(name: string): boolean {
  return nameSkeleton(name).split(" ").length >= 2;
}

/** An account and the name the reader knows it by. */
export interface NamedAccount {
  accountId: string;
  name: string;
}

/** Accounts by every form of their name; every account under a form is kept. */
export function nameIndex(accounts: Iterable<NamedAccount>): ReadonlyMap<string, readonly NamedAccount[]> {
  const index = new Map<string, NamedAccount[]>();
  for (const account of accounts) {
    for (const form of nameSkeletons(account.name)) {
      const held = index.get(form);
      if (held === undefined) index.set(form, [account]);
      else held.push(account);
    }
  }
  return index;
}

/**
 * The account of `index` whose name reads as `name` and is not `accountId`, if any. An account
 * that is itself in the index does not hide another account under the same name.
 */
export function sameNameElsewhere(
  index: ReadonlyMap<string, readonly NamedAccount[]>,
  accountId: string,
  name: string | null,
): NamedAccount | null {
  if (name === null) return null;
  for (const form of nameSkeletons(name)) {
    const match = index.get(form)?.find((account) => account.accountId !== accountId);
    if (match !== undefined) return match;
  }
  return null;
}

const friendIndexes = new WeakMap<readonly ContactSnapshot[], FriendNames>();

interface FriendNames {
  index: ReadonlyMap<string, readonly NamedAccount[]>;
  /** Answers already given for this friends list, by account and name. */
  answers: Map<string, NamedAccount | null>;
}

/** The most answers one friends list keeps; past it, it starts over. */
const MAX_ANSWERS = 20_000;

function friendNames(contacts: readonly ContactSnapshot[]): FriendNames {
  let names = friendIndexes.get(contacts);
  if (names === undefined) {
    const friends = contacts.filter((contact) => contact.state === "accepted");
    names = {
      index: nameIndex(
        friends.flatMap((contact) => {
          const name = contact.profile?.displayName.trim() ?? "";
          return name.length > 0 ? [{ accountId: contact.accountId, name }] : [];
        }),
      ),
      answers: new Map(),
    };
    friendIndexes.set(contacts, names);
  }
  return names;
}

/**
 * The friend whose name `accountId` shows as `name` without being them: another accepted
 * friend under a name that reads as this one. The account itself is never returned, but a
 * friend who renames to another friend's name is. Answered once per account and name for each
 * friends list.
 */
export function impersonatedFriend(
  contacts: readonly ContactSnapshot[],
  accountId: string,
  name: string | null,
): NamedAccount | null {
  if (name === null) return null;
  const names = friendNames(contacts);
  const key = `${accountId}\n${name}`;
  const known = names.answers.get(key);
  if (known !== undefined) return known;
  const answer = sameNameElsewhere(names.index, accountId, name);
  if (names.answers.size >= MAX_ANSWERS) names.answers.clear();
  names.answers.set(key, answer);
  return answer;
}

const distinctiveFriends = new WeakMap<NamedAccount, boolean>();

/**
 * [`impersonatedFriend`] for a timeline or a member list, where a mark repeats on every message
 * group: only a friend whose name is distinctive (`distinctiveName`), so an honest stranger who
 * shares a common first name with a friend carries no mark there. Decisions warn of any match.
 */
export function impersonatedFriendInLists(
  contacts: readonly ContactSnapshot[],
  accountId: string,
  name: string | null,
): NamedAccount | null {
  const friend = impersonatedFriend(contacts, accountId, name);
  if (friend === null) return null;
  let distinctive = distinctiveFriends.get(friend);
  if (distinctive === undefined) {
    distinctive = distinctiveName(friend.name);
    distinctiveFriends.set(friend, distinctive);
  }
  return distinctive ? friend : null;
}

const memberIndexes = new WeakMap<readonly ScopedSpaceMember[], ReadonlyMap<string, readonly NamedAccount[]>>();

/** A Space's loaded members by the skeleton of the name they signed, built once per list. */
export function memberNameIndex(members: readonly ScopedSpaceMember[]): ReadonlyMap<string, readonly NamedAccount[]> {
  let index = memberIndexes.get(members);
  if (index === undefined) {
    index = nameIndex(
      members.flatMap((member) => {
        const name = member.displayName?.trim() ?? "";
        return name.length > 0 ? [{ accountId: member.accountId, name }] : [];
      }),
    );
    memberIndexes.set(members, index);
  }
  return index;
}
