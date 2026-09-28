import { Ban, Clock3, EyeOff, Plus, QrCode, RefreshCw, UsersRound } from "lucide-react";

import { NavSlot } from "../../app/shell/RegionSlots";
import type { ProfileSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubCopyField } from "../../shared/ui/primitive/HubCopyField";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { FriendCodeCard } from "./FriendCodeCard";
import type { PeopleCollection } from "./PeopleList";

const COLLECTION_ICON: Record<PeopleCollection, typeof UsersRound> = {
  accepted: UsersRound,
  pending: Clock3,
  ignored: EyeOff,
  blocked: Ban,
};

/**
 * People's nav column (design-system 9.6, 10.11): the collections (Friends,
 * Pending, Ignored, Blocked, each with a count), "Add friend", "Your friend
 * code" (`FriendCodeCard`, plan slice FF1) and, as its fallback, the long
 * invite (Prepare invite when there is none, else a CopyField and Show QR).
 * The collections switch which list the stage shows; they are not routes, so
 * they use the nav-item anatomy directly as same-page selections.
 */
export function PeopleNav({
  accountId,
  profile,
  friendInvite,
  counts,
  active,
  onSelectCollection,
  onAddFriend,
  onPrepareInvite,
  preparingInvite,
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  friendInvite: string | null;
  counts: Record<PeopleCollection, number>;
  active: PeopleCollection;
  onSelectCollection(collection: PeopleCollection): void;
  onAddFriend(): void;
  onPrepareInvite(): void;
  preparingInvite: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.people;
  const openModal = useUtilityStore((state) => state.openModal);
  const collections: readonly [PeopleCollection, string][] = [
    ["accepted", text.accepted],
    ["pending", text.pending],
    ["ignored", text.ignored],
    ["blocked", text.blocked],
  ];

  return (
    <NavSlot label={text.title}>
      <div data-scope="people-nav" data-part="root">
        <div data-scope="people-nav" data-part="header">
          <h2 data-scope="people-nav" data-part="section-title" data-type="section-label">
            {text.title}
          </h2>
          <HubIconButton
            size="compact"
            label={text.addFriend}
            icon={<Plus aria-hidden="true" />}
            disabled={profile === null}
            data-focus-origin="add-person-trigger"
            onClick={onAddFriend}
          />
        </div>
        {profile === null && (
          <p data-scope="people-nav" data-part="note" data-type="caption">
            {text.profileRequiredForRequest}
          </p>
        )}
        <ul data-scope="people-nav" data-part="collections" aria-label={text.title}>
          {collections.map(([value, label]) => {
            const Icon = COLLECTION_ICON[value];
            const selected = active === value;
            const count = counts[value];
            return (
              <li key={value} data-scope="people-nav" data-part="item">
                <button
                  type="button"
                  data-scope="nav-item"
                  data-part="root"
                  data-selected={selected ? "" : undefined}
                  aria-current={selected ? "true" : undefined}
                  onClick={() => onSelectCollection(value)}
                >
                  <span data-scope="nav-item" data-part="icon" aria-hidden="true">
                    <Icon size={17} />
                  </span>
                  <span data-scope="nav-item" data-part="label" data-type="nav-item">
                    {label}
                  </span>
                  {count > 0 && (
                    <span data-scope="nav-item" data-part="meta">
                      <HubBadge
                        kind={value === "pending" ? "attention" : "count"}
                        tone={value === "pending" ? "warning" : "neutral"}
                        size="sm"
                        value={count}
                      />
                    </span>
                  )}
                </button>
              </li>
            );
          })}
        </ul>
        <FriendCodeCard accountId={accountId} />
        <div data-scope="people-nav" data-part="invite" aria-label={text.friendInvite}>
          {friendInvite === null ? (
            <HubButton
              type="button"
              variant="quiet"
              size="sm"
              busy={preparingInvite}
              icon={<RefreshCw aria-hidden="true" />}
              onClick={onPrepareInvite}
            >
              {text.prepareFriendInvite}
            </HubButton>
          ) : (
            <>
              <HubCopyField
                value={friendInvite}
                label={text.friendInvite}
                copyLabel={messages.ui.copyField.copy}
                copiedLabel={messages.ui.copyField.copied}
                failedLabel={messages.ui.copyField.failed}
                format="middle"
              />
              <HubButton
                type="button"
                variant="quiet"
                size="sm"
                icon={<QrCode aria-hidden="true" />}
                data-focus-origin="friend-code-qr-trigger"
                onClick={() =>
                  void openModal({
                    kind: "friend-code-qr",
                    target: { accountId },
                    origin: "friend-code-qr-trigger",
                  })
                }
              >
                {text.showFriendInviteQr}
              </HubButton>
            </>
          )}
        </div>
      </div>
    </NavSlot>
  );
}
