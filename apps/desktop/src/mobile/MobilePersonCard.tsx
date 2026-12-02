import { BackupBuddyProfile } from "../shared/backup/BackupBuddyProfile";
import { BotBadge } from "../features/people/BotBadge";
import type { ContactSnapshot } from "../bridge/backend";
import { useI18n } from "../i18n/I18nProvider";
import { ProfileAvatar } from "../features/profile/ProfilePhotoZoom";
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
    <div className="mobile-person-identity"><ProfileAvatar accountId={contact.accountId} name={shownName} size="xl" presence={presence} />
      <div><h3 dir="auto" data-user-text="">{shownName}</h3>{status && <p dir="auto" data-user-text="">{status}</p>}</div>
    </div>
    <AccountIdentity accountId={contact.accountId} claimedName={contact.profile?.displayName ?? null} />
    {contact.profile?.about && <p className="mobile-person-about" dir="auto" data-user-text="">{contact.profile.about}</p>}
    <BackupBuddyProfile peer={contact.accountId} name={name} />
    <div className="mobile-person-actions">
      {contact.state === "accepted" && <><HubButton variant="primary" onClick={onMessage}>{text.message}</HubButton>
        <HubButton variant="secondary" disabled={busy} onClick={onRemove}>{text.removeFriend}</HubButton></>}
      {contact.canBlock && <HubButton variant="ghost" disabled={busy} onClick={onBlock}>{text.blockEllipsis}</HubButton>}
      {contact.state === "blocked" && <HubButton variant="secondary" disabled={busy} onClick={onUnblock}>{text.unblock}</HubButton>}
      {contact.state === "pending" && <>
        {contact.canAccept && <HubButton variant="primary" state={Boolean(busy) ? "busy" : "idle"} disabled={busy} onClick={onAccept}>{text.accept}</HubButton>}
        {contact.canIgnore && <HubButton variant="secondary" disabled={busy} onClick={onIgnore}>{text.ignore}</HubButton>}
      </>}
    </div>
  </section>;
}

/** A profile opened from a message/member, with only the fields this device actually knows. */
export function MobilePublicProfile({ accountId, name, status, activity = null, about, banner, presence, bot = false, ai = false }: {
  accountId: string; name: string; status: string | null; about: string | null;
  /** What the person shares as doing now, already formatted. */
  activity?: string | null;
  banner: string | null | undefined; presence: "online" | "offline" | null;
  /** The account declares itself automated: a BOT badge after the name. */
  bot?: boolean;
  /** An AI model operates the bot: an AI badge after the BOT badge. */
  ai?: boolean;
}) {
  const shownName = useMobilePersonName(name, accountId);
  return <section className="mobile-person-card">
    <ProfileBannerArt accountId={accountId} banner={banner} />
    <div className="mobile-person-identity"><ProfileAvatar accountId={accountId} name={shownName} size="xl" presence={presence} />
      <div><h3 dir="auto" data-user-text="">{shownName}{bot && <> <BotBadge ai={ai} /></>}</h3>{status && <p dir="auto" data-user-text="">{status}</p>}{activity && <p data-type="caption" dir="auto" data-user-text="">{activity}</p>}</div>
    </div>
    <AccountIdentity accountId={accountId} claimedName={name} />
    {about && <p className="mobile-person-about" dir="auto" data-user-text="">{about}</p>}
    <BackupBuddyProfile peer={accountId} name={name} />
  </section>;
}
