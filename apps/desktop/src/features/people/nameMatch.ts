// Names that read the same (owner, 2026-10-24: "an impersonator may use a friend's exact name
// without being that friend"). A display name is a person's own words, so two accounts may carry
// the same one, or one that only looks the same: other letter case, Turkish dotted and dotless i,
// accents, invisible or direction marks, extra spaces, a 0 for an O, a Cyrillic а for a Latin a.
// `nameSkeleton` folds all of that away, and the indexes below look a skeleton up in one step.
// Every index is built once per list (the snapshot's contacts, a Space's loaded members) and
// shared, so a timeline asks once per author and never walks a list per message. Pure.

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";

/** Invisible and direction-changing characters: zero-width marks, joiners, bidi embeddings and isolates. */
const INVISIBLE = /[­͏؜ᅟᅠ឴឵᠋-᠏​-‏‪-‮⁠-⁯ㅤ︀-️﻿ﾠ]/gu;

/** Letters and digits drawn like another, after case folding: what a look-alike swaps in. */
const CONFUSABLES: Readonly<Record<string, string>> = {
  // Latin lines and rings.
  "0": "o",
  "1": "l",
  i: "l",
  "|": "l",
  // Cyrillic.
  а: "a",
  в: "b",
  е: "e",
  і: "l",
  ј: "j",
  к: "k",
  м: "m",
  н: "h",
  о: "o",
  р: "p",
  с: "c",
  т: "t",
  у: "y",
  х: "x",
  ѕ: "s",
  // Greek.
  α: "a",
  ε: "e",
  ι: "l",
  κ: "k",
  ν: "v",
  ο: "o",
  ρ: "p",
  τ: "t",
  χ: "x",
};

/** One name in the form two look-alike names share; empty for a name with no visible letters. */
export function nameSkeleton(name: string): string {
  const folded = name
    .normalize("NFKC")
    .replace(INVISIBLE, "")
    // Turkish i: a dotted capital and a dotless small i are the same letter as i to a reader.
    .replace(/[İı]/gu, "i")
    .toLowerCase()
    .normalize("NFD")
    .replace(/\p{M}/gu, "");
  let skeleton = "";
  for (const character of folded) skeleton += CONFUSABLES[character] ?? character;
  return skeleton.replace(/\s+/gu, " ").trim();
}

/** An account and the name the reader knows it by. */
export interface NamedAccount {
  accountId: string;
  name: string;
}

/** Accounts by the skeleton of their name; the first one listed under a skeleton keeps it. */
export function nameIndex(accounts: Iterable<NamedAccount>): ReadonlyMap<string, NamedAccount> {
  const index = new Map<string, NamedAccount>();
  for (const account of accounts) {
    const skeleton = nameSkeleton(account.name);
    if (skeleton.length > 0 && !index.has(skeleton)) index.set(skeleton, account);
  }
  return index;
}

/** The account of `index` whose name reads as `name` and is not `accountId`, if any. */
export function sameNameElsewhere(
  index: ReadonlyMap<string, NamedAccount>,
  accountId: string,
  name: string | null,
): NamedAccount | null {
  if (name === null) return null;
  const skeleton = nameSkeleton(name);
  if (skeleton.length === 0) return null;
  const match = index.get(skeleton);
  return match !== undefined && match.accountId !== accountId ? match : null;
}

const friendIndexes = new WeakMap<readonly ContactSnapshot[], FriendNames>();

interface FriendNames {
  friends: ReadonlySet<string>;
  index: ReadonlyMap<string, NamedAccount>;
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
      friends: new Set(friends.map((contact) => contact.accountId)),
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
 * The friend whose name `accountId` shows as `name` without being them: someone who is not the
 * reader's friend under a name that reads as a friend's. A friend's own account is never one.
 * Answered once per account and name for each friends list.
 */
export function impersonatedFriend(
  contacts: readonly ContactSnapshot[],
  accountId: string,
  name: string | null,
): NamedAccount | null {
  if (name === null) return null;
  const names = friendNames(contacts);
  if (names.friends.has(accountId)) return null;
  const key = `${accountId}\n${name}`;
  const known = names.answers.get(key);
  if (known !== undefined) return known;
  const answer = sameNameElsewhere(names.index, accountId, name);
  if (names.answers.size >= MAX_ANSWERS) names.answers.clear();
  names.answers.set(key, answer);
  return answer;
}

const memberIndexes = new WeakMap<readonly ScopedSpaceMember[], ReadonlyMap<string, NamedAccount>>();

/** A Space's loaded members by the skeleton of the name they signed, built once per list. */
export function memberNameIndex(members: readonly ScopedSpaceMember[]): ReadonlyMap<string, NamedAccount> {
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
