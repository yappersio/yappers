// An account's code as people compare it (decision, 2026-10-24: "we can't trust a nickname"): the
// first 16 hex digits of its account id, in four groups of four. 64 bits cannot be ground to match a
// chosen account, and the code is the start of the full id, so either can be checked against the
// other. Every place a person decides about someone else's account shows it the same way.

/** The digits per group of a code or a full id. */
const GROUP = 4;
/** The account id's leading hex digits a code shows: 64 bits. */
const CODE_DIGITS = 16;

function grouped(hex: string): string {
  const groups: string[] = [];
  for (let start = 0; start < hex.length; start += GROUP) groups.push(hex.slice(start, start + GROUP));
  return groups.join(" ");
}

/** `accountId`'s code: its first 16 hex digits, upper case, in four groups of four ("87AB 12CD 34EF 5601"). */
export function accountFingerprint(accountId: string): string {
  return grouped(accountId.slice(0, CODE_DIGITS).toUpperCase());
}

/** The full account id in the same groups, for reading it out; what is copied stays the bare id. */
export function accountIdGroups(accountId: string): string {
  return grouped(accountId.toUpperCase());
}
