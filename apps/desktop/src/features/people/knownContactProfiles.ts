// The last profile a contact's card gave this session (0.0.1 test #200). A pending request
// carries a preview name; accepting it used to drop that name until the full profile card arrived,
// so People and Home showed "Friend 70FB" for a few seconds. The backend keeps the preview only
// for a pending contact (`account_projection/request.rs`), not in the accepted contact, so this
// device-local map remembers the last non-null profile and the screens read it while the canonical
// contact has none. It is bounded, never persisted, and cleared when the account changes; the
// canonical profile always wins once it arrives.

import type { ContactSnapshot } from "../../bridge/backend";

type ContactProfile = NonNullable<ContactSnapshot["profile"]>;

/** At most this many peers are remembered; contacts themselves are bounded well below it. */
const MAX_KNOWN_PROFILES = 512;

let activeAccountId: string | null = null;
const profiles = new Map<string, ContactProfile>();

/** Starts a new account's session; a different account starts with no borrowed names. */
export function activateKnownContactProfiles(accountId: string): void {
  if (activeAccountId === accountId) return;
  activeAccountId = accountId;
  profiles.clear();
}

/** Remembers `contact`'s profile, keeping a full card over a request's preview. */
export function rememberContactProfile(accountId: string, contact: ContactSnapshot): void {
  activateKnownContactProfiles(accountId);
  const profile = contact.profile;
  if (profile === null || profile.displayName.trim() === "") return;
  const previous = profiles.get(contact.accountId);
  if (previous !== undefined && previous.revision !== null && profile.revision === null) return;
  profiles.delete(contact.accountId);
  profiles.set(contact.accountId, profile);
  if (profiles.size > MAX_KNOWN_PROFILES) {
    const oldest = profiles.keys().next().value;
    if (oldest !== undefined) profiles.delete(oldest);
  }
}

/** Remembers every contact in a snapshot that carries a profile. */
export function rememberContactProfiles(accountId: string, contacts: readonly ContactSnapshot[]): void {
  activateKnownContactProfiles(accountId);
  for (const contact of contacts) rememberContactProfile(accountId, contact);
}

/** The last profile this session saw for `accountId`, or null. */
export function knownContactProfile(accountId: string): ContactProfile | null {
  return profiles.get(accountId) ?? null;
}

/** `contact` with its known profile filled in when the canonical snapshot has none. */
export function contactWithKnownProfile(contact: ContactSnapshot): ContactSnapshot {
  if (contact.profile !== null) return contact;
  const known = knownContactProfile(contact.accountId);
  return known === null ? contact : { ...contact, profile: known };
}
