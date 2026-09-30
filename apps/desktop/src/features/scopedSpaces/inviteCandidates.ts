// Who the invite flow can invite (test round 1, wave 3, T41), pure. The people are the account's
// accepted friends, who are also the people it has direct messages with: an invite goes to each as
// a direct message, so nobody else can be reached this way. A friend who is already in the Space is
// left out, and a friend the account blocks stops being a friend, so a blocked person never shows.
// Membership and blocks can change while the dialog is open, so `inviteEligibility` asks again when
// Invite is pressed and again on a retry.

import type { ContactSnapshot } from "../../bridge/backend";
import { shortId } from "../../shared/format/shortId";
import { matchRange } from "../../shared/ui/primitive/HubCombobox";

/** One person the flow invites: the account and the name the status lines use. */
export interface InvitePerson {
  accountId: string;
  name: string;
}

/** A friend the picker offers, by the label it shows. */
export interface InviteCandidate extends InvitePerson {
  /** `name`, with the short account id after it when another friend has the same name. */
  label: string;
}

/** A candidate the search matches, with the run of its label to mark. */
export interface InviteMatch {
  candidate: InviteCandidate;
  match: readonly [number, number] | null;
}

/** What the picker can offer now: the friends, or why it cannot. */
export type PickerAvailability = "loading" | "failed" | "no_friends" | "everyone_in" | "ready";

/** Why a person cannot be invited now; `ok` when they can. */
export type InviteEligibility = "ok" | "member" | "blocked" | "not_friend";

function friendName(contact: ContactSnapshot): string {
  const name = contact.profile?.displayName.trim() ?? "";
  return name === "" ? shortId(contact.accountId) : name;
}

/**
 * The friends the picker offers: every accepted friend not in `memberIds`, in the order the
 * account lists them. Two friends of one name are told apart by the short id after it; the twin
 * check reads every friend, so a label does not change when the other twin joins the Space.
 */
export function inviteCandidates(
  contacts: readonly ContactSnapshot[],
  memberIds: ReadonlySet<string>,
): InviteCandidate[] {
  const friends = contacts.filter((contact) => contact.state === "accepted");
  const names = friends.map(friendName);
  const candidates: InviteCandidate[] = [];
  friends.forEach((friend, index) => {
    if (memberIds.has(friend.accountId)) return;
    const name = names[index];
    const shared = names.filter((other) => other === name).length > 1;
    candidates.push({
      accountId: friend.accountId,
      name,
      label: shared ? `${name} (${shortId(friend.accountId)})` : name,
    });
  });
  return candidates;
}

/** The name the invite dialog calls `accountId` by: the contact's display name, else the short id. */
export function personNameOf(contacts: readonly ContactSnapshot[], accountId: string): string {
  const contact = contacts.find((entry) => entry.accountId === accountId);
  return contact === undefined ? shortId(accountId) : friendName(contact);
}

/** How many accepted friends the account has (the picker tells "no friends" from "all are in"). */
export function friendCount(contacts: readonly ContactSnapshot[]): number {
  return contacts.filter((contact) => contact.state === "accepted").length;
}

/** What the picker can offer (pure): the member list must be known, and someone must be left to pick. */
export function pickerAvailability(
  members: "loading" | "ready" | "failed",
  friends: number,
  candidates: number,
): PickerAvailability {
  if (members !== "ready") return members;
  if (friends === 0) return "no_friends";
  return candidates === 0 ? "everyone_in" : "ready";
}

/** The candidate whose label is exactly `label` once trimmed (a picked or typed one), else `null`. */
export function candidateByLabel(
  candidates: readonly InviteCandidate[],
  label: string,
): InviteCandidate | null {
  const wanted = label.trim();
  return candidates.find((candidate) => candidate.label === wanted) ?? null;
}

/**
 * The candidates the search leaves, not yet chosen, in the account's order, each with the run of
 * its label the query matched. An empty query keeps every one; matching ignores case and marks.
 */
export function searchCandidates(
  candidates: readonly InviteCandidate[],
  chosen: readonly InvitePerson[],
  query: string,
): InviteMatch[] {
  const taken = new Set(chosen.map((person) => person.accountId));
  const wanted = query.trim();
  const found: InviteMatch[] = [];
  for (const candidate of candidates) {
    if (taken.has(candidate.accountId)) continue;
    const match = matchRange(candidate.label, wanted);
    if (wanted !== "" && match === null) continue;
    found.push({ candidate, match });
  }
  return found;
}

/** `chosen` with `person` added last; a person already chosen is not added twice. */
export function addPerson(chosen: readonly InvitePerson[], person: InvitePerson): InvitePerson[] {
  if (chosen.some((entry) => entry.accountId === person.accountId)) return [...chosen];
  return [...chosen, { accountId: person.accountId, name: person.name }];
}

/** `chosen` without `accountId`. */
export function removePerson(chosen: readonly InvitePerson[], accountId: string): InvitePerson[] {
  return chosen.filter((person) => person.accountId !== accountId);
}

/**
 * Whether `accountId` can be invited now: not in the Space (`memberIds`, or `null` while the member
 * list is unknown, when the backend's own refusal is the check), and an accepted friend. A blocked
 * contact is named `blocked`; anyone the account holds no friendship with, or no longer does, is
 * `not_friend`.
 */
export function inviteEligibility(
  accountId: string,
  contacts: readonly ContactSnapshot[],
  memberIds: ReadonlySet<string> | null,
): InviteEligibility {
  if (memberIds?.has(accountId) === true) return "member";
  const contact = contacts.find((entry) => entry.accountId === accountId);
  if (contact === undefined) return "not_friend";
  if (contact.state === "blocked") return "blocked";
  return contact.state === "accepted" ? "ok" : "not_friend";
}
