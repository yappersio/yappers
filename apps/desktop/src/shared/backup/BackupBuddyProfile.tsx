import { useStore } from "zustand";
import { ShieldCheck } from "lucide-react";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";
import { HubButton } from "../ui/primitive/HubButton";
import { backupBuddyStore, openBackupBuddy } from "../../features/backup/backupBuddyStore";
import { useBackupBuddyCopy } from "../../features/backup/backupBuddyCopy";
import { buddyProtection, protectingFriends } from "../../features/backup/backupBuddyModel";
import "../../features/backup/backupBuddies.css";

export function BackupBuddyProfile({ peer, name }: { peer: string; name: string }) {
  const state = useStore(backupBuddyStore);
  const text = useBackupBuddyCopy();
  const friend = useCanonicalStore(
    (s) =>
      s.loadState.kind === "ready" &&
      s.loadState.snapshot.account.state === "ready" &&
      s.loadState.snapshot.account.contacts.some(
        (c) => c.accountId === peer && c.state === "accepted",
      ),
  );
  if (state.accountId === peer) return <BackupProtectionStatus />;
  if (!friend || !state.accountId) return null;
  const buddy = state.status?.buddies.find((entry) => entry.accountId === peer);
  return (
    <div className="backup-buddy-profile" data-backup-buddy-peer={peer}>
      {buddy?.trusted && (
        <span className="backup-buddy-badge">
          <ShieldCheck size={14} aria-hidden="true" />
          {text.badge}
        </span>
      )}
      {buddy?.trustsBack && !buddy.trusted ? (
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
        </p>
      ) : (
        <HubButton
          size="sm"
          variant="quiet"
          icon={<ShieldCheck size={16} />}
          onClick={(event) => openBackupBuddy(peer, name, event.currentTarget)}
        >
          {buddy?.trusted ? text.states[buddyProtection(buddy)] : text.action}
        </HubButton>
      )}
    </div>
  );
}
export function BackupProtectionStatus() {
  const status = useStore(backupBuddyStore, (s) => s.status);
  const text = useBackupBuddyCopy();
  return (
    <p className="backup-protection">
      <ShieldCheck size={16} aria-hidden="true" />
      {text.protected(protectingFriends(status))}
    </p>
  );
}
