import { openReport, personReport } from "../features/reporting/reportStore";
import { BackupBuddyProfile } from "../shared/backup/BackupBuddyProfile";
import type { ContactSnapshot } from "../bridge/backend";
import { useI18n } from "../i18n/I18nProvider";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { AccountIdentity } from "../shared/ui/identity/AccountIdentity";
import { ProfileBannerArt } from "../features/profile/ProfileBannerArt";
import { useMobilePersonName } from "./mobilePeopleCopy";
import "./MobilePeople.css";

export function MobilePersonCard({ contact, name, status, presence, busy, onMessage, onRemove, onBlock, onUnblock, onAccept, onIgnore }: {
  contact: ContactSnapshot; name: string; status: string | null; presence: "online" | "offline" | null; busy: boolean;
  onMessage(): void; onRemove(): void; onBlock(): void; onUnblock(): void; onAccept(): void; onIgnore(): void;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const shownName = useMobilePersonName(name, contact.accountId);
  return <section className="mobile-person-card" aria-labelledby="mobile-person-profile-title">
    <h2 id="mobile-person-profile-title">{messages.messages.profileEyebrow}</h2>
    <ProfileBannerArt accountId={contact.accountId} banner={contact.profile?.banner} />
    <div className="mobile-person-identity"><HubAvatar seed={contact.accountId} name={shownName} size="xl" standalone={false} presence={presence} />
      <div><h3 dir="auto">{shownName}</h3>{status && <p dir="auto">{status}</p>}</div>
    </div>
    <AccountIdentity accountId={contact.accountId} claimedName={contact.profile?.displayName ?? null} />
    {contact.profile?.about && <p className="mobile-person-about" dir="auto">{contact.profile.about}</p>}
    <BackupBuddyProfile peer={contact.accountId} name={name} />
    <div className="mobile-person-actions">
      {contact.state === "accepted" && <><HubButton variant="primary" onClick={onMessage}>{text.message}</HubButton>
        <HubButton variant="secondary" disabled={busy} onClick={onRemove}>{text.removeFriend}</HubButton></>}
      {contact.canBlock && <HubButton variant="quiet" disabled={busy} onClick={onBlock}>{text.blockEllipsis}</HubButton>}
      <HubButton variant="quiet" onClick={() => openReport(personReport(contact.accountId,name))}>{messages.reporting.report}</HubButton>
      {contact.state === "blocked" && <HubButton variant="secondary" disabled={busy} onClick={onUnblock}>{text.unblock}</HubButton>}
      {contact.state === "pending" && <>
        {contact.canAccept && <HubButton variant="primary" busy={busy} disabled={busy} onClick={onAccept}>{text.accept}</HubButton>}
        {contact.canIgnore && <HubButton variant="secondary" disabled={busy} onClick={onIgnore}>{text.ignore}</HubButton>}
      </>}
    </div>
  </section>;
}

/** A profile opened from a message/member, with only the fields this device actually knows. */
export function MobilePublicProfile({ accountId, name, status, about, banner, presence }: {
  accountId: string; name: string; status: string | null; about: string | null;
  banner: string | null | undefined; presence: "online" | "offline" | null;
}) {
  const shownName = useMobilePersonName(name, accountId);
  return <section className="mobile-person-card">
    <ProfileBannerArt accountId={accountId} banner={banner} />
    <div className="mobile-person-identity"><HubAvatar seed={accountId} name={shownName} size="xl" standalone={false} presence={presence} />
      <div><h3 dir="auto">{shownName}</h3>{status && <p dir="auto">{status}</p>}</div>
    </div>
    <AccountIdentity accountId={accountId} claimedName={name} />
    {about && <p className="mobile-person-about" dir="auto">{about}</p>}
    <BackupBuddyProfile peer={accountId} name={name} />
  </section>;
}
