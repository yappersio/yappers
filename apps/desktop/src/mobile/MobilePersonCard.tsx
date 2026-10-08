import { useState } from "react";
import type { ContactSnapshot } from "../bridge/backend";
import { useI18n } from "../i18n/I18nProvider";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import { HubButton } from "../shared/ui/primitive/HubButton";
import { HubCopyField } from "../shared/ui/primitive/HubCopyField";
import { HubDisclosure } from "../shared/ui/primitive/HubDisclosure";
import { ProfileBannerArt } from "../features/profile/ProfileBannerArt";
import { useMobilePersonName } from "./mobilePeopleCopy";
import "./MobilePeople.css";

export function MobilePersonCard({ contact, name, status, presence, busy, onMessage, onRemove, onBlock, onUnblock, onAccept, onIgnore }: {
  contact: ContactSnapshot; name: string; status: string | null; presence: "online" | "offline" | null; busy: boolean;
  onMessage(): void; onRemove(): void; onBlock(): void; onUnblock(): void; onAccept(): void; onIgnore(): void;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const [advanced, setAdvanced] = useState(false);
  const shownName = useMobilePersonName(name, contact.accountId);
  return <section className="mobile-person-card" aria-labelledby="mobile-person-profile-title">
    <h2 id="mobile-person-profile-title">{messages.messages.profileEyebrow}</h2>
    <ProfileBannerArt accountId={contact.accountId} banner={contact.profile?.banner} />
    <div className="mobile-person-identity"><HubAvatar seed={contact.accountId} name={shownName} size="xl" standalone={false} presence={presence} />
      <div><h3 dir="auto">{shownName}</h3>{status && <p dir="auto">{status}</p>}</div>
    </div>
    {contact.profile?.about && <p className="mobile-person-about" dir="auto">{contact.profile.about}</p>}
    <div className="mobile-person-actions">
      {contact.state === "accepted" && <><HubButton variant="primary" onClick={onMessage}>{text.message}</HubButton>
        <HubButton variant="secondary" disabled={busy} onClick={onRemove}>{text.removeFriend}</HubButton></>}
      {contact.canBlock && <HubButton variant="quiet" disabled={busy} onClick={onBlock}>{text.blockEllipsis}</HubButton>}
      {contact.state === "blocked" && <HubButton variant="secondary" disabled={busy} onClick={onUnblock}>{text.unblock}</HubButton>}
      {contact.state === "pending" && <>
        {contact.canAccept && <HubButton variant="primary" busy={busy} disabled={busy} onClick={onAccept}>{text.accept}</HubButton>}
        {contact.canIgnore && <HubButton variant="secondary" disabled={busy} onClick={onIgnore}>{text.ignore}</HubButton>}
      </>}
    </div>
    <HubDisclosure open={advanced} onOpenChange={setAdvanced} trigger={messages.messages.profileAdvanced}>
      <HubCopyField value={contact.accountId} label={text.accountIdLabel} copyLabel={messages.ui.copyField.copy}
        copiedLabel={messages.ui.copyField.copied} failedLabel={messages.ui.copyField.failed} format="middle" />
    </HubDisclosure>
  </section>;
}

/** A profile opened from a message/member, with only the fields this device actually knows. */
export function MobilePublicProfile({ accountId, name, status, about, banner, presence }: {
  accountId: string; name: string; status: string | null; about: string | null;
  banner: string | null | undefined; presence: "online" | "offline" | null;
}) {
  const { messages } = useI18n();
  const shownName = useMobilePersonName(name, accountId);
  const [advanced, setAdvanced] = useState(false);
  return <section className="mobile-person-card">
    <ProfileBannerArt accountId={accountId} banner={banner} />
    <div className="mobile-person-identity"><HubAvatar seed={accountId} name={shownName} size="xl" standalone={false} presence={presence} />
      <div><h3 dir="auto">{shownName}</h3>{status && <p dir="auto">{status}</p>}</div>
    </div>
    {about && <p className="mobile-person-about" dir="auto">{about}</p>}
    <HubDisclosure open={advanced} onOpenChange={setAdvanced} trigger={messages.messages.profileAdvanced}>
      <HubCopyField value={accountId} label={messages.people.accountIdLabel} copyLabel={messages.ui.copyField.copy}
        copiedLabel={messages.ui.copyField.copied} failedLabel={messages.ui.copyField.failed} format="middle" />
    </HubDisclosure>
  </section>;
}
