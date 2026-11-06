import { createContext, useCallback, useContext, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Users, UserRound, X } from "lucide-react";
import type { ContactSnapshot } from "../../../bridge/backend";
import { useI18n } from "../../../i18n/I18nProvider";
import { usePersonPresenceLookup } from "../../../shared/presence/contactPresenceStore";
import { useHubFloating, playMorph } from "../../../shared/ui/overlay/useHubFloating";
import { useLayer } from "../../../shared/ui/overlay/layerStack";
import { useLayerRoot } from "../../../shared/ui/overlay/useLayerRoot";
import { useCanonicalStore } from "../../../state/canonical/canonicalStore";
import { AccountIdentity } from "../../../shared/ui/identity/AccountIdentity";
import { ProfileSummary } from "../../profile/ProfileSummary";
import { useKnownMemberNames, contactDisplayName, unnamedContactName } from "../../people/personName";
import type { WorkspaceSource } from "../model/types";
import { underlyingSource } from "./sourceModel";

type OpenProfile = (peerId: string, anchor?: HTMLElement | null) => void;
const WorkspaceProfileContext = createContext<OpenProfile | null>(null);
export function useWorkspaceOpenProfile(): OpenProfile | null { return useContext(WorkspaceProfileContext); }

/** One popover per Workspace route; all author/recipient triggers target this owner. */
export function WorkspaceProfileProvider({ accountId, contacts, children }: { accountId: string; contacts: readonly ContactSnapshot[]; children: ReactNode }) {
  const [target, setTarget] = useState<{ peerId: string; anchor: HTMLElement | null } | null>(null);
  const open = useCallback<OpenProfile>((peerId, anchor) => setTarget({ peerId, anchor: anchor ?? (document.activeElement instanceof HTMLElement ? document.activeElement : null) }), []);
  useEffect(() => setTarget(null), [accountId]);
  return <WorkspaceProfileContext.Provider value={open}>{children}{target !== null && <WorkspaceProfilePopover accountId={accountId} contacts={contacts} peerId={target.peerId} anchor={target.anchor} onClose={() => setTarget(null)} />}</WorkspaceProfileContext.Provider>;
}

function WorkspaceProfilePopover({ accountId, contacts, peerId, anchor, onClose }: { accountId: string; contacts: readonly ContactSnapshot[]; peerId: string; anchor: HTMLElement | null; onClose(): void }) {
  const { messages } = useI18n();
  const layer = useLayerRoot("floating");
  const content = useRef<HTMLElement>(null), titleId = useId();
  const [open, setOpen] = useState(true);
  const close = useCallback(() => setOpen(false), []);
  useEffect(() => setOpen(true), [peerId, anchor]);
  const floating = useHubFloating("popover", { open, onOpenChange: setOpen, placement: "bottom-start" });
  useLayoutEffect(() => { floating.refs.setReference(anchor); }, [anchor, floating.refs]);
  useEffect(() => { if (!open && !floating.mounted) onClose(); }, [open, floating.mounted, onClose]);
  useLayer(floating.mounted, { closing: !open, kind: "popover", modal: false, element: () => content.current, inside: node => anchor?.contains(node) ?? false, onDismiss: close, returnFocus: true });
  useLayoutEffect(() => { if (!open || !floating.isPositioned) return; if (content.current && anchor) playMorph(content.current, anchor.getBoundingClientRect()); content.current?.focus({ preventScroll: true }); }, [anchor, peerId, open, floating.isPositioned]);
  const node = <div {...floating.positionerProps} data-scope="popover" data-part="positioner" className="hub-has-scope hub-scope-popover hub-has-part hub-part-positioner"><section ref={content} className="workspace-profile hub-has-scope hub-scope-popover hub-has-part hub-part-content" role="dialog" aria-labelledby={titleId} tabIndex={-1} data-scope="popover" data-part="content" data-size="md" data-status={floating.status} data-side={floating.side}><button type="button" className="workspace-recipient-button" aria-label={messages.common.close} onClick={close}><X size={16} /></button><WorkspaceProfileSummary accountId={accountId} peerId={peerId} contacts={contacts} titleId={titleId} /></section></div>;
  return layer === null ? node : createPortal(node, layer);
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
  // The account's hints and code, with the claimed-name check, as PersonProfileModal shows them.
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
