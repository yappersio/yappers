// The one member context menu (0.0.1 test #98): the items of a member's row in the members panel
// (`memberMenuItems`: person actions, Report, the Roles submenu, kick, ban, ...), offered wherever a
// member can be right-clicked or long-pressed outside that panel -- the author name and avatar of a
// chat message, a voice participant -- filtered only by what the reader may do. Everything the menu
// needs is read from the stores when it is asked for: nothing of it exists while it is closed.

import { useEffect, useMemo, type ReactNode } from "react";

import type { ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";
import {
  HubContextMenuLayer,
  type ContextMenuPosition,
  type HubMenuEntry,
} from "../../shared/ui/primitive/HubMenu";
import { useCanonicalStore } from "../../state/canonical/canonicalStore";

import { memberMenuItems, type MemberRowContext } from "./memberRowActions";
import { useMemberRelation, type MemberRelation } from "./memberRelation";
import { createMemberViewCache } from "./memberSections";
import { timeoutsByAccount } from "./scopedModerationPackModel";
import { useScopedModeration } from "./ScopedModerationDialog";
import { useScopedOwnershipOffer } from "./ScopedOwnershipOffer";
import { usableScopedPermissions } from "./scopedSpaceCapabilities";
import { fetchScopedSpaceModeration } from "./scopedSpaceQueries";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedMembersKey,
  scopedModerationKey,
  scopedRolesKey,
} from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";
import { scopedMemberNames } from "./scopedTimelineAdapter";

const NO_CONTACTS: readonly ContactSnapshot[] = [];
const NO_MEMBERS: never[] = [];

/** Who the menu is about, and where it opens. */
export interface MemberMenuTarget {
  accountId: string;
  position: ContextMenuPosition;
  /** The element focus returns to; `null` for a pointer. */
  anchor: HTMLElement | null;
}

/**
 * The items of one member's menu in `spaceId` (`memberMenuItems`, the members panel's own),
 * read from the stores, and the dialog some of them open (render `dialog`). A member this device
 * has not loaded offers nothing. `addFriend` replaces the panel's own Add friend, where a surface
 * has a way of its own. Use it only while the menu is open: it asks for the reader's standing.
 */
export function useScopedMemberMenuItems(
  spaceId: string,
  targetAccountId: string,
  addFriend?: (accountId: string, name: string) => void,
): { items: HubMenuEntry[]; dialog: ReactNode } {
  const { messages } = useI18n();
  const accountId = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.accountId
      : "",
  );
  const localName = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? (state.loadState.snapshot.account.profile?.displayName ?? null)
      : null,
  );
  const contacts = useCanonicalStore((state) =>
    state.loadState.kind === "ready" && state.loadState.snapshot.account.state === "ready"
      ? state.loadState.snapshot.account.contacts
      : NO_CONTACTS,
  );
  const acceptSnapshot = useCanonicalStore((state) => state.acceptSnapshot);
  const list = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const space = list?.kind === "spaceList" ? (list.spaces.find((item) => item.spaceId === spaceId) ?? null) : null;
  const membersEntry = useScopedSpaceQuery(accountId, scopedMembersKey(spaceId));
  const rolesEntry = useScopedSpaceQuery(accountId, scopedRolesKey(spaceId));
  const moderationEntry = useScopedSpaceQuery(accountId, scopedModerationKey(spaceId));
  const moderate = useScopedModeration(spaceId);
  const transfer = useScopedOwnershipOffer(spaceId, space?.name ?? "");
  const relation = useMemberRelation(accountId, spaceId, localName, acceptSnapshot);
  // This menu has no panel to hold a refusal: it is raised as a toast with its reason, never dropped
  // (test 0.0.1 #150; the members panel shows its own).
  const { failure, dismissFailure } = relation;
  useEffect(() => {
    if (failure === null) return;
    toast.show({ tone: "warning", title: messages.shortCodes.memberRequestFailed(failure.name),
      description: messages.people.error(failure.errorCode), dedupeKey: `member-friend:${failure.accountId}` });
    dismissFailure();
  }, [dismissFailure, failure, messages]);

  // The reader's standing (what it may moderate) is read once the menu is asked for.
  useEffect(() => {
    void fetchScopedSpaceModeration(scopedSpaceQueryStore, spaceId);
  }, [spaceId]);

  const members = membersEntry?.kind === "members" ? membersEntry.members : NO_MEMBERS;
  const roles = useMemo(() => (rolesEntry?.kind === "roles" ? rolesEntry.roles : []), [rolesEntry]);
  const permissions = useMemo(() => usableScopedPermissions(space), [space]);
  const reported = moderationEntry?.kind === "moderation" ? moderationEntry.moderation : null;
  const moderation = useMemo(
    () =>
      reported === null
        ? null
        : {
            ...reported,
            canKick: reported.canKick && permissions.includes("kick"),
            canBan: reported.canBan && permissions.includes("ban"),
            canUnban: reported.canUnban && permissions.includes("unban"),
            canPurge: reported.canPurge && permissions.includes("delete_others_messages"),
            canTimeOut: reported.canTimeOut && permissions.includes("moderate_members"),
            canSetJoinGuard: reported.canSetJoinGuard && permissions.includes("manage_space"),
          },
    [permissions, reported],
  );
  const timeouts = useMemo(() => timeoutsByAccount(reported?.timedOut ?? []), [reported]);
  const relations = useMemo(() => new Map(contacts.map((contact) => [contact.accountId, contact.state])), [contacts]);
  const viewsOf = useMemo(() => createMemberViewCache(), []);

  const items = useMemo<HubMenuEntry[]>(() => {
    const member = members.find((candidate) => candidate.accountId === targetAccountId);
    if (member === undefined) return [];
    const naming = {
      localAccountId: accountId,
      localName,
      youLabel: messages.scopedSpaces.authorYou,
      contacts,
      memberNames: scopedMemberNames(members),
    };
    const view = viewsOf([member], null, naming, roles)[0];
    if (view === undefined) return [];
    const context: MemberRowContext = {
      spaceId,
      readerAccountId: accountId,
      standing: { isOwner: space?.isOwner ?? false, isAdmin: space?.isAdmin ?? false, permissions },
      moderation,
      rolesEntry,
      held: permissions,
      timeouts,
      hidingSelf: false,
      register: () => undefined,
      onModerate: moderate,
      onTransfer: transfer.start,
      relationOf: (id): MemberRelation => relations.get(id) ?? null,
      onRelation: (action, id, name) =>
        action === "addFriend" && addFriend !== undefined
          ? addFriend(id, name)
          : relation.onRelation(action, id, name),
      sendingFriendRequests: relation.sending,
    };
    return memberMenuItems(view, context, messages);
  }, [
    accountId, addFriend, contacts, localName, members, messages, moderate, moderation, permissions, relation,
    relations, roles, rolesEntry, space, spaceId, targetAccountId, timeouts, transfer.start, viewsOf,
  ]);

  return { items, dialog: transfer.dialog };
}

/** The member menu, open at `target`; nothing opens for a member this device has not loaded. */
export function ScopedMemberContextMenu({
  spaceId,
  target,
  onClose,
}: {
  spaceId: string;
  target: MemberMenuTarget;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const { items, dialog } = useScopedMemberMenuItems(spaceId, target.accountId);
  return (
    <>
      {items.length > 0 && (
        <HubContextMenuLayer
          label={messages.scopedSpaces.memberMenuLabel}
          items={items}
          position={target.position}
          anchor={target.anchor}
          onClose={onClose}
        />
      )}
      {dialog}
    </>
  );
}
