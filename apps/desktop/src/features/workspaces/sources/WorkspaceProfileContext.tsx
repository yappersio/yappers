import { Users, UserRound } from "lucide-react";
import type { ContactSnapshot } from "../../../bridge/backend";
import { useI18n } from "../../../i18n/I18nProvider";
import { usePersonPresenceLookup } from "../../../shared/presence/contactPresenceStore";
import { useCanonicalStore } from "../../../state/canonical/canonicalStore";
import { AccountIdentity } from "../../../shared/ui/identity/AccountIdentity";
import { usePersonProfileHost } from "../../profile/PersonProfileHost";
import { ProfileSummary } from "../../profile/ProfileSummary";
import { useKnownMemberNames, contactDisplayName, unnamedContactName } from "../../people/personName";
import type { WorkspaceSource } from "../model/types";
import { underlyingSource } from "./sourceModel";

type OpenProfile = (peerId: string, anchor?: HTMLElement | null) => void;

/**
 * A Workspace's author and recipient triggers open the app's one person-profile popover; the
 * Workspace route no longer owns a second profile layer of its own.
 */
export function useWorkspaceOpenProfile(): OpenProfile | null {
  return usePersonProfileHost();
}

export function WorkspaceProfileSummary({ accountId, peerId, contacts, titleId }: { accountId: string; peerId: string; contacts: readonly ContactSnapshot[]; titleId?: string }) {
  const { messages } = useI18n();
  const names = useKnownMemberNames();
  const presence = usePersonPresenceLookup(accountId);
  const contact = contacts.find(row => row.accountId === peerId) ?? null;
  const friend = contact?.state === "accepted" ? contact : null;
  const localProfile = useCanonicalStore(state => state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready" ? state.loadState.snapshot.account.profile : null);
  const profile = peerId === accountId ? localProfile : friend?.profile;
  const unnamed = unnamedContactName({ accountId: peerId, state: contact?.state ?? "pending" }, messages);
  const name = peerId === accountId ? profile?.displayName ?? unnamed : contact !== null ? contactDisplayName(contact, names, messages) : names.get(peerId) ?? unnamed;
  const shown = presence(peerId, profile?.status ?? null);
  // The account's hints and code, with the claimed-name check, as the person profile card shows them.
  const identity = <div data-scope="person-card" data-part="field" data-field="account" className="hub-has-scope hub-scope-person-card hub-has-part hub-part-field">
    <dt data-type="section-label">{messages.people.identity.fieldLabel}</dt>
    <dd><AccountIdentity accountId={peerId} claimedName={friend === null ? name : null} /></dd>
  </div>;
  return <section data-scope="person-card" data-part="root" className="hub-scope-person-card"><ProfileSummary scope="person-card" titleId={titleId} accountId={peerId} name={name} presence={profile ? shown.dot : null} status={profile ? shown.label : null} about={profile?.about ?? null} aboutLabel={messages.people.aboutLabel} banner={profile?.banner} fields={identity} /></section>;
}

export function WorkspaceRecipient({ source, onMembers }: { source: WorkspaceSource; onMembers(): void }) {
  const { localeTag } = useI18n(), open = useWorkspaceOpenProfile();
  const target = underlyingSource(source), dm = target.kind === "dm";
  const label = localeTag.startsWith("tr") ? (dm ? "Profil" : "Üyeler") : (dm ? "Profile" : "Members");
  return <button type="button" className="workspace-recipient-button" aria-label={label} aria-haspopup={dm ? "dialog" : undefined} onClick={event => { if (target.kind === "dm") open?.(target.peerId, event.currentTarget); else onMembers(); }}>{dm ? <UserRound size={16} /> : <Users size={16} />}</button>;
}
