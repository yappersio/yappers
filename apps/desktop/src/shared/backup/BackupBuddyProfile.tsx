import { useStore } from "zustand";
import { ShieldCheck } from "lucide-react";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { HubButton } from "../ui/primitive/HubButton";
import { HubInfoTip, HubTermTip } from "../ui/primitive/HubInfoTip";
import { HubTooltip } from "../ui/primitive/HubTooltip";
import { useI18n } from "../../i18n/I18nProvider";
import { backupBuddyStore, openBackupBuddy } from "../../features/backup/backupBuddyStore";
import { useBackupBuddyCopy } from "../../features/backup/backupBuddyCopy";
import { buddyProtection } from "../../features/backup/backupBuddyModel";
import "../../features/backup/backupBuddies.css";

function useAcceptedFriend(peer: string): boolean {
  return useCanonicalStore(
    (s) =>
      s.loadState.kind === "ready" &&
      s.loadState.snapshot.account.state === "ready" &&
      s.loadState.snapshot.account.contacts.some(
        (c) => c.accountId === peer && c.state === "accepted",
      ),
  );
}

/**
 * The action under a friend's profile (test 0.0.1 #45): "Make trusted friend" with its (?), or,
 * when the friend already trusts this account, the note that offers to trust them back. Once
 * trusted, the "Trusted" tag in the profile's chip row (`TrustedFriendTag`) says so instead.
 */
export function BackupBuddyProfile({ peer, name }: { peer: string; name: string }) {
  const state = useStore(backupBuddyStore);
  const text = useBackupBuddyCopy();
  const friend = useAcceptedFriend(peer);
  if (state.accountId === peer) return <BackupProtectionStatus />;
  if (!friend || !state.accountId) return null;
  const buddy = state.status?.buddies.find((entry) => entry.accountId === peer);
  if (buddy?.trusted) return null;
  return (
    <div className="backup-buddy-profile">
      {buddy?.trustsBack ? (
        <p className="backup-buddy-note" data-backup-buddy-note="">
          <em>
            {text.note}
            <HubButton
              type="button"
              variant="link"
              size="sm"
              className="backup-buddy-link"
              data-backup-buddy-add-back=""
              onClick={(event) => openBackupBuddy(peer, name, event.currentTarget)}
            >
              <em>{text.addBack}</em>
            </HubButton>
          </em>
          <HubTermTip term="trustedFriend" />
        </p>
      ) : (
        <span className="backup-buddy-action">
          <HubButton
            size="sm"
            variant="quiet"
            icon={<ShieldCheck size={16} />}
            onClick={(event) => openBackupBuddy(peer, name, event.currentTarget)}
          >
            {text.action(name)}
          </HubButton>
          <HubTermTip term="trustedFriend" />
        </span>
      )}
    </div>
  );
}

/**
 * The "Trusted" tag in a friend's chip row (test 0.0.1 #46), right after the friendship chip, for a
 * friend this account trusts. It opens the trusted-friend settings; a request the friend has not
 * returned yet reads "Waiting for approval" with a (?) saying what it waits for, and the settled
 * states say theirs in the tag's tooltip.
 */
export function TrustedFriendTag({ peer, name }: { peer: string; name: string }) {
  const state = useStore(backupBuddyStore);
  const text = useBackupBuddyCopy();
  const tips = useI18n().messages.common.infoTips;
  const friend = useAcceptedFriend(peer);
  const buddy = state.status?.buddies.find((entry) => entry.accountId === peer);
  if (!friend || !state.accountId || state.accountId === peer || !buddy?.trusted) return null;
  const protection = buddyProtection(buddy);
  const pending = protection === "trusted";
  const tag = (
    <button
      type="button"
      className="backup-buddy-tag"
      aria-label={`${text.tag} · ${text.states[protection]} · ${text.manage}`}
      data-backup-buddy-tag={protection}
      onClick={(event) => openBackupBuddy(peer, name, event.currentTarget)}
    >
      <ShieldCheck size={13} aria-hidden="true" />
      {text.tag}
      {pending && <span className="backup-buddy-tag-state">{` · ${text.states.trusted}`}</span>}
    </button>
  );
  return (
    <li data-kind="trusted-friend" data-tone="trusted"
      className="hub-has-scope hub-scope-account-identity hub-has-part hub-part-hint backup-buddy-hint"
    >
      {pending ? tag : <HubTooltip kind="description" content={text.states[protection]}>{tag}</HubTooltip>}
      {pending && <HubInfoTip label={tips.trustedPending.label}>{tips.trustedPending.text(name)}</HubInfoTip>}
    </li>
  );
}

export function BackupProtectionStatus() {
  const state = useStore(backupBuddyStore);
  const text = useBackupBuddyCopy();
  const { localeTag } = useI18n();
  const contacts = useCanonicalStore((s) =>
    s.loadState.kind === "ready" && s.loadState.snapshot.account.state === "ready"
      ? s.loadState.snapshot.account.contacts : [],
  );
  const buddies = state.status?.buddies ?? [];
  const enabled = state.status?.enabled === true;
  const nameOf = (accountId: string) => {
    const contact = contacts.find((entry) => entry.accountId === accountId);
    return contact?.profile?.displayName?.trim() || accountId.slice(0, 12);
  };
  const names = (entries: readonly { accountId: string }[]) =>
    new Intl.ListFormat(localeTag, { style: "long", type: "conjunction" })
      .format(entries.map((entry) => nameOf(entry.accountId)));
  // Who protects this account, and whom this account protects; both are real trust facts.
  const protectsYou = enabled ? buddies.filter((buddy) => buddy.trustsBack) : [];
  const youProtect = enabled ? buddies.filter((buddy) => buddy.trusted) : [];
  if (protectsYou.length === 0 && youProtect.length === 0) return null;
  return (
    <p className="backup-protection">
      <ShieldCheck size={16} aria-hidden="true" />
      <span>
        {protectsYou.length > 0 && <span>{text.protectedBy(names(protectsYou))}</span>}
        {protectsYou.length > 0 && youProtect.length > 0 && " · "}
        {youProtect.length > 0 && <span>{text.youProtect(names(youProtect))}</span>}
      </span>
    </p>
  );
}
