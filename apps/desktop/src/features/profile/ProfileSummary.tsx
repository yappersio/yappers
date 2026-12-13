import { BackupBuddyProfile } from "../../shared/backup/BackupBuddyProfile";
import { BotBadge } from "../people/BotBadge";
import type { ReactNode } from "react";

import { ProfileAvatar } from "./ProfilePhotoZoom";
import { ProfileBannerArt } from "./ProfileBannerArt";

/**
 * A person's profile as their friends see it (C25): the banner, the avatar, the name, the status
 * and the about, each absent when empty, then the surface's own `fields`. The People card, the
 * conversation profile and Settings' own preview all draw it, so the preview is what friends see.
 * `scope` is the surface's styling scope.
 */
export function ProfileSummary({
  scope,
  titleId,
  accountId,
  name,
  presence = null,
  status,
  activity = null,
  about,
  aboutLabel,
  banner,
  bot = false,
  ai = false,
  fields,
  backupBuddies = true,
}: {
  scope: "person-card" | "messages-profile";
  titleId?: string;
  accountId: string;
  name: string;
  presence?: "online" | "offline" | null;
  status: string | null;
  /** What the person shares as doing now, already formatted in the reader's language. */
  activity?: string | null;
  about: string | null;
  aboutLabel: string;
  banner: string | null | undefined;
  /** The account declares itself automated: a BOT badge after the name. */
  bot?: boolean;
  /** An AI model operates the bot: an AI badge after the BOT badge. */
  ai?: boolean;
  fields?: ReactNode;
  /** The protection line (who keeps whose backup) under the card; Settings' preview of how others see the card leaves it out. */
  backupBuddies?: boolean;
}) {
  const part = (partName: string) =>
    `hub-has-scope hub-scope-${scope} hub-has-part hub-part-${partName}`;
  const statusText = status?.trim() ?? "";
  const activityText = activity?.trim() ?? "";
  const aboutText = about?.trim() ?? "";
  return (
    <>
      <ProfileBannerArt accountId={accountId} banner={banner} />
      <div data-scope={scope} data-part="identity" className={part("identity")}>
        <ProfileAvatar accountId={accountId} name={name} presence={activityText.length > 0 ? null : presence} size="2xl" />
        <h3 id={titleId} data-scope={scope} data-part="name" data-type="space-title"
          data-user-text="" className={part("name")}
        >
          {name}
          {bot && <> <BotBadge ai={ai} /></>}
        </h3>
        {statusText.length > 0 && (
          <p data-scope={scope} data-part="status" data-type="caption" dir="auto"
            data-user-text="" className={part("status")}
          >
            {statusText}
          </p>
        )}
        {activityText.length > 0 && (
          <p data-scope={scope} data-part="activity" data-type="caption" dir="auto"
            data-user-text="" className={part("activity")}
          >
            {activityText}
          </p>
        )}
      </div>
      {(aboutText.length > 0 || fields !== undefined) && (
        <dl data-scope={scope} data-part="fields" className={part("fields")}>
          {aboutText.length > 0 && (
            <div data-scope={scope} data-part="field" className={part("field")}>
              <dt data-type="section-label">{aboutLabel}</dt>
              <dd data-type="body" dir="auto" data-user-text="">{aboutText}</dd>
            </div>
          )}
          {fields}
        </dl>
      )}
      {backupBuddies && <BackupBuddyProfile peer={accountId} name={name} />}
    </>
  );
}
