import { useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { TrustedFriendTag } from "../../shared/backup/BackupBuddyProfile";
import { anatomyClass } from "../../shared/ui/anatomy";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { useAccountHints } from "./useAccountHints";
import { VerifiedFriendTag } from "../friendSafety/FriendSafetyWords";

export function PersonProfileBadges({
  ownerAccountId,
  accountId,
  name,
}: {
  ownerAccountId: string;
  accountId: string;
  name: string;
}) {
  const { messages } = useI18n();
  const [expanded, setExpanded] = useState(false);
  const hints = useAccountHints(accountId);
  const spaces = hints.find((hint) => hint.kind === "sharedSpaces")?.spaces ?? [];
  const more = spaces.length - 4;
  return (
    <ul data-scope="account-identity" data-part="hints" data-profile-badges=""
      className={anatomyClass("account-identity", "hints")}
      aria-label={messages.people.identity.hintsLabel}>
      {hints.some((hint) => hint.kind === "friend") && (
        <li data-kind="friend" data-tone="trusted"
          className={anatomyClass("account-identity", "hint")}>
          {messages.people.contactState("accepted")}
        </li>
      )}
      <VerifiedFriendTag accountId={ownerAccountId} peerAccountId={accountId} friend />
      <TrustedFriendTag peer={accountId} name={name} />
      {(expanded ? spaces : spaces.slice(0, 4)).map((space) => (
        <li key={space.spaceId} className={anatomyClass("account-identity", "hint")}>
          <span className={anatomyClass("account-identity", "hint-text")}
            data-user-text="" dir="auto">{space.name}</span>
        </li>
      ))}
      {more > 0 && <li>
        <HubButton variant="ghost" size="xs" aria-expanded={expanded}
          aria-label={
            `${expanded ? "−" : "+"}${more} ${messages.people.identity.sharedSpaces(more)}`
          }
          onClick={() => setExpanded(!expanded)}>
          {expanded ? "−" : "+"}{more}
        </HubButton>
      </li>}
    </ul>
  );
}
