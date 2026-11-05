import { Ban, Clock3, EyeOff, Plus, QrCode, RefreshCw, UsersRound } from "lucide-react";

import { NavSlot } from "../../app/shell/RegionSlots";
import type { ProfileSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { HubBadge } from "../../shared/ui/primitive/HubBadge";
import { HubButton, HubIconButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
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
 * Pending, Ignored, Blocked; only answerable incoming requests have a badge), "Add friend", "Your friend
 * code" (`FriendCodeCard` compact, plan slice FF1) and, as its quiet
 * fallback, one line for the long invite: its QR dialog (with the invite to
 * copy) when there is one, a preparing line while it prepares itself, and
 * Retry friend invite after a failure.
 * The collections switch which list the stage shows; they are not routes, so
 * they use the nav-item anatomy directly as same-page selections.
 */
export function PeopleNav({
  accountId,
  profile,
  friendInvite,
  incomingPendingCount,
  active,
  onSelectCollection,
  onAddFriend,
  onPrepareInvite,
  preparingInvite,
}: {
  accountId: string;
  profile: ProfileSnapshot | null;
  friendInvite: string | null;
  incomingPendingCount: number;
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
      <div data-scope="people-nav" data-part="root"
        className="hub-has-scope hub-scope-people-nav hub-has-part hub-part-root"
      >
        <div data-scope="people-nav" data-part="header"
          className="hub-has-scope hub-scope-people-nav hub-has-part hub-part-header"
        >
          <h2 data-scope="people-nav" data-part="section-title" data-type="section-label"
            className="hub-has-scope hub-scope-people-nav hub-has-part hub-part-section-title"
          >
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
          <p data-scope="people-nav" data-part="note" data-type="caption"
            className="hub-has-scope hub-scope-people-nav hub-has-part hub-part-note"
          >
            {text.profileRequiredForRequest}
          </p>
        )}
        <ul data-scope="people-nav" data-part="collections" aria-label={text.title}
          className="hub-has-scope hub-scope-people-nav hub-has-part hub-part-collections"
        >
          {collections.map(([value, label]) => {
            const Icon = COLLECTION_ICON[value];
            const selected = active === value;
            const count = value === "pending" ? incomingPendingCount : 0;
            return (
              <li key={value} data-scope="people-nav" data-part="item"
                className="hub-has-scope hub-scope-people-nav hub-has-part hub-part-item"
              >
                <button
                  type="button"
                  data-scope="nav-item"
                  data-part="root"
                  data-selected={selected ? "" : undefined}
                  aria-current={selected ? "true" : undefined}
                  aria-label={count > 0 ? `${label}, ${text.incomingRequestCount(count)}` : undefined}
                  onClick={() => onSelectCollection(value)}
                  className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-root"
                >
                  <span data-scope="nav-item" data-part="icon" aria-hidden="true"
                    className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-icon"
                  >
                    <Icon size={17} />
                  </span>
                  <span data-scope="nav-item" data-part="label" data-type="nav-item"
                    className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-label"
                  >
                    {label}
                  </span>
                  {count > 0 && (
                    <span data-scope="nav-item" data-part="meta"
                      className="hub-has-scope hub-scope-nav-item hub-has-part hub-part-meta"
                    >
                      <HubBadge
                        kind="attention"
                        tone="warning"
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
        {/* The friend code and its QR fallback: one sharing block, the QR line right under it. */}
        <div data-scope="people-nav" data-part="share"
          className="hub-has-scope hub-scope-people-nav hub-has-part hub-part-share"
        >
          {!isMobileRuntime() && <FriendCodeCard accountId={accountId} compact />}
          <div data-scope="people-nav" data-part="invite" aria-label={text.friendInvite}
            className="hub-has-scope hub-scope-people-nav hub-has-part hub-part-invite"
          >
            {friendInvite === null && preparingInvite ? (
              <p data-scope="people-nav" data-part="invite-note" data-type="caption" role="status"
                className="hub-has-scope hub-scope-people-nav hub-has-part hub-part-invite-note"
              >
                <HubSpinner size={12} />
                <span>{text.friendInvitePreparing}</span>
              </p>
            ) : friendInvite === null ? (
              // The long ticket is only the short code's fallback: when it could not be prepared,
              // one quiet line says so, with a compact retry beside it -- never a standing button.
              <p data-scope="people-nav" data-part="invite-note" data-type="caption"
                className="hub-has-scope hub-scope-people-nav hub-has-part hub-part-invite-note"
              >
                <span>{text.friendInviteUnavailable}</span>
                <HubButton
                  type="button"
                  variant="link"
                  size="xs"
                  icon={<RefreshCw aria-hidden="true" size={12} />}
                  onClick={onPrepareInvite}
                >
                  {text.prepareFriendInvite}
                </HubButton>
              </p>
            ) : (
              <HubButton
                type="button"
                variant="quiet"
                size="sm"
                icon={<QrCode aria-hidden="true" size={14} />}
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
            )}
          </div>
        </div>
      </div>
    </NavSlot>
  );
}
