import type { ReactNode } from "react";
import { ProfileBannerArt } from "../features/profile/ProfileBannerArt";
import { HubAvatar } from "../shared/ui/primitive/HubAvatar";
import "./MobileProfile.css";
import { BackupProtectionStatus } from "../shared/backup/BackupBuddyProfile";

export function MobileProfileHeader({ accountId, name, banner, label, about, status, aboutLabel, children }: {
  accountId: string; name: string; banner: string | null | undefined; label: string;
  about: string; status: string; aboutLabel: string; children: ReactNode;
}) {
  return <section className="mobile-profile-header" aria-label={label}>
    <div className="mobile-profile-banner"><ProfileBannerArt accountId={accountId} banner={banner} /></div>
    <div className="mobile-profile-photo-row">
      <HubAvatar seed={accountId} name={name} size="2xl" standalone={false} />
      <div className="mobile-profile-photo-actions">{children}</div>
    </div>
    <strong className="mobile-profile-name" data-user-text="">{name}</strong>
    {status.trim() && <p className="mobile-profile-status" dir="auto">{status}</p>}
    {about.trim() && <dl className="mobile-profile-about"><dt>{aboutLabel}</dt><dd dir="auto">{about}</dd></dl>}
    <BackupProtectionStatus />
  </section>;
}

export function MobileProfileFields({ children }: { children: ReactNode }) {
  return <div className="mobile-profile-fields">{children}</div>;
}
