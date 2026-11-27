// Roles, Admins, moderation, channel access, channel permission overrides and
// the history policy for the scoped preview backend: every
// `scopedRolesBridge.ts`, `scopedModerationBridge.ts`,
// `scopedChannelAccessBridge.ts`, `scopedChannelPermissionsBridge.ts` and
// `scopedHistoryBridge.ts` command, refusing with the same closed codes the
// real commands do. A purge or prune (P-MODERATION-SCALE) counts and deletes
// nothing in the preview: the preview holds no signed history to delete.

import { hexId } from "./ids.mjs";
import { assertName, refuse, scope, VOICE_CHANGED_EVENT } from "./scoped-context.mjs";
import { ALL_PERMISSIONS, findMember, permissionsOf } from "./scoped-state.mjs";

/** The permissions a channel overrides (`RoomPermissions::CHANNEL_OVERRIDABLE`). */
const OVERRIDABLE_PERMISSIONS = ["add_reactions", "attach_files", "pin_messages", "stream"];

/**
 * #197: the Space relays this preview device already uses, by their canonical URL, and what
 * its live read answers for them; every other pin is address only. One Space holds all three
 * states the popover can show.
 */
const LIVE_SPACE_RELAYS = new Map([
  ["https://night-relay.example.org/", "connected"],
  ["https://radio-relay.example.org/", "connecting"],
]);

/**
 * R7-4: how this device trusts `space`'s relays: `changed` once it pins one the user did not
 * trust (`trustedRelays`, the pins when trusted).
 */
function relayTrust(space) {
  if (space.trustedRelays === undefined) return "off";
  return (space.relays ?? []).every((url) => space.trustedRelays.includes(url)) ? "trusted" : "changed";
}

function sameTarget(left, right) {
  return left.kind === right.kind && (left.kind !== "role" || left.roleId === right.roleId);
}

/** `list` as the protocol sends it: known names only, in ascending order. */
function named(list) {
  return ALL_PERMISSIONS.filter((permission) => list.includes(permission));
}

/** A category's permission layers by category id; the category summary itself carries none. */
const categoryLayers = new Map();

function layersOf(category) {
  return categoryLayers.get(category.categoryId) ?? [];
}

/** The category a channel sits in, or `null`. */
function categoryOf(space, channel) {
  return space.categories.find((candidate) => candidate.categoryId === channel.categoryId) ?? null;
}

/**
 * A channel follows a category only after a sync names it (`permissionSource`); moving it changes
 * nothing, and the source may be another category or a deleted one.
 */
function channelSynced(space, channel) {
  return (
    channel.permissionSource != null &&
    categoryOf(space, channel)?.categoryId === channel.permissionSource.categoryId
  );
}

/** The layers that decide the channel: its source category's while it follows one, else its own. */
function effectiveOverrides(space, channel) {
  return channel.permissionSource != null
    ? layersOf({ categoryId: channel.permissionSource.categoryId })
    : (channel.permissionOverrides ?? []);
}

/** The category whose layers apply, as the read states it: its name, and whether it is gone. */
function sourceOf(space, channel) {
  const source = channel.permissionSource;
  if (source == null) return null;
  const live = space.categories.find((candidate) => candidate.categoryId === source.categoryId);
  return { categoryId: source.categoryId, name: live?.name ?? source.name, archived: live === undefined };
}

/** What the local account holds once `overrides` adjust the Space's permissions. */
function heldWith(space, local, overrides) {
  const member = findMember(space, local);
  let held = permissionsOf(space, local);
  // The owner and the Admins hold every permission whatever an override says.
  if (member !== null && space.ownerAccountId !== local && member.isAdmin !== true) {
    const layer = (target) => overrides.find((override) => sameTarget(override.target, target));
    const everyone = layer({ kind: "everyone" });
    if (everyone !== undefined) {
      held = held.filter((permission) => !everyone.deny.includes(permission));
      held = [...held, ...everyone.allow];
    }
    const layers = member.roleIds
      .map((roleId) => layer({ kind: "role", roleId }))
      .filter((found) => found !== undefined);
    const denied = layers.flatMap((found) => found.deny);
    held = held.filter((permission) => !denied.includes(permission));
    held = [...held, ...layers.flatMap((found) => found.allow)];
  }
  return named(held);
}

function sameGrantee(left, right) {
  if (left.kind !== right.kind) return false;
  switch (left.kind) {
    case "role":
      return left.roleId === right.roleId;
    case "member":
      return left.accountId === right.accountId;
    default:
      return true;
  }
}

export function governanceHandlers(context) {
  const { state } = context;

  function role(space, roleId) {
    const found = space.roles.find((candidate) => candidate.roleId === roleId);
    if (found === undefined) refuse("scoped_not_found");
    return found;
  }

  function subject(space, accountId) {
    const member = findMember(space, accountId);
    if (member === null) refuse("scoped_not_member");
    return member;
  }

  function categoryRecord(space, categoryId) {
    const found = space.categories.find((candidate) => candidate.categoryId === categoryId);
    if (found === undefined) refuse("scoped_not_found");
    return found;
  }

  /** The validated override layer `args` states, refusing as the real command does. */
  function overrideLayer(space, args) {
    const listed = [...(args.allow ?? []), ...(args.deny ?? [])];
    if (
      !Array.isArray(args.allow) ||
      !Array.isArray(args.deny) ||
      new Set(listed).size !== listed.length ||
      listed.some((permission) => !OVERRIDABLE_PERMISSIONS.includes(permission)) ||
      args.allow.join() !== named(args.allow).join() ||
      args.deny.join() !== named(args.deny).join()
    ) {
      refuse("scoped_invalid_input");
    }
    if (args.target?.kind === "role") role(space, args.target.roleId);
    else if (args.target?.kind !== "everyone") refuse("scoped_invalid_input");
    const held = permissionsOf(space, context.localAccountId());
    if (listed.some((permission) => !held.includes(permission))) refuse("scoped_rejected");
    return { target: structuredClone(args.target), allow: [...args.allow], deny: [...args.deny] };
  }

  function assertRoleSubjectEditable(space, member) {
    const local = context.localAccountId();
    const owner = space.ownerAccountId === local;
    if (member.accountId === space.ownerAccountId && !owner) refuse("scoped_rejected");
    if (member.isAdmin && !owner && findMember(space, local)?.isAdmin !== true) {
      refuse("scoped_rejected");
    }
  }

  /** A role's permissions as sent: known names the local account itself holds, none twice. */
  function assertGrantablePermissions(space, permissions) {
    const held = permissionsOf(space, context.localAccountId());
    if (
      !Array.isArray(permissions) ||
      new Set(permissions).size !== permissions.length ||
      permissions.some((permission) => !ALL_PERMISSIONS.includes(permission))
    ) {
      refuse("scoped_invalid_input");
    }
    if (permissions.some((permission) => !held.includes(permission))) refuse("scoped_rejected");
  }

  /** A write that answers its own operation id and invalidates the Space. */
  function spaceOperation(space, kind) {
    context.invalidate(scope.space(space.spaceId));
    return { operationId: context.nextId(kind) };
  }

  /** Removes `accountId` from the Space as a kick or ban does, and from its voice channels. */
  function removeMember(space, accountId) {
    space.members = space.members.filter((member) => member.accountId !== accountId);
    for (const channel of space.channels) {
      channel.participants = channel.participants.filter(
        (participant) => participant.accountId !== accountId,
      );
    }
  }

  function moderationTarget(args, permission) {
    const space = context.memberSpace(args.spaceId);
    context.requirePermission(space, permission);
    if (args.accountId === space.ownerAccountId) refuse("scoped_rejected");
    return space;
  }

  function accessChannel(args) {
    const space = context.memberSpace(args.spaceId);
    context.requirePermission(space, "manage_channels");
    return { space, channel: context.channel(space, args.channelId) };
  }

  return {
    scoped_space_roles(args) {
      const space = context.memberSpace(args.spaceId);
      const local = context.localAccountId();
      return {
        offers: space.ownershipOffers.map((offer) => ({
          offerId: offer.offerId,
          heirAccountId: offer.heirAccountId,
          mine: offer.heirAccountId === local,
          byMe: offer.offeringAccountId === local,
        })),
        roles: space.roles.map((candidate) => ({
          roleId: candidate.roleId,
          name: candidate.name,
          permissions: ALL_PERMISSIONS.filter((permission) =>
            candidate.permissions.includes(permission),
          ),
          // Test round 1, T10: a fixture role names no look.
          color: candidate.color ?? null,
          badge: candidate.badge ?? null,
          hoist: candidate.hoist === true,
          memberCount: space.members.filter((member) =>
            member.roleIds.includes(candidate.roleId),
          ).length,
        })),
      };
    },
    scoped_define_role(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_roles");
      assertName(args.name);
      assertGrantablePermissions(space, args.permissions);
      const defined = {
        roleId: context.nextId("role"),
        name: args.name,
        permissions: [...args.permissions],
        color: args.color ?? null,
        badge: args.badge ?? null,
        hoist: args.hoist === true,
      };
      space.roles.push(defined);
      context.invalidate(scope.space(space.spaceId));
      return { roleId: defined.roleId };
    },
    scoped_update_role(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_roles");
      const updated = role(space, args.roleId);
      assertName(args.name);
      assertGrantablePermissions(space, args.permissions);
      updated.name = args.name;
      updated.permissions = [...args.permissions];
      updated.color = args.color ?? null;
      updated.badge = args.badge ?? null;
      updated.hoist = args.hoist === true;
      return spaceOperation(space, "role");
    },
    scoped_delete_role(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_roles");
      const deleted = role(space, args.roleId);
      space.roles = space.roles.filter((candidate) => candidate !== deleted);
      for (const member of space.members) {
        member.roleIds = member.roleIds.filter((roleId) => roleId !== deleted.roleId);
      }
      for (const channel of space.channels) {
        channel.grants = channel.grants.filter(
          (grant) => grant.grantee.kind !== "role" || grant.grantee.roleId !== deleted.roleId,
        );
      }
      return spaceOperation(space, "role");
    },
    scoped_assign_role(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_roles");
      const assigned = role(space, args.roleId);
      const member = subject(space, args.accountId);
      assertRoleSubjectEditable(space, member);
      assertGrantablePermissions(space, assigned.permissions);
      if (member.roleIds.includes(assigned.roleId)) refuse("scoped_rejected");
      member.roleIds.push(assigned.roleId);
      return spaceOperation(space, "assignment");
    },
    scoped_unassign_role(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_roles");
      const unassigned = role(space, args.roleId);
      const member = subject(space, args.accountId);
      assertRoleSubjectEditable(space, member);
      if (!member.roleIds.includes(unassigned.roleId)) refuse("scoped_not_found");
      member.roleIds = member.roleIds.filter((roleId) => roleId !== unassigned.roleId);
      context.invalidate(scope.space(space.spaceId));
      return { operationIds: [context.nextId("unassignment")] };
    },
    scoped_appoint_admin(args) {
      const space = context.memberSpace(args.spaceId);
      context.requireOwner(space);
      const member = subject(space, args.accountId);
      if (member.accountId === space.ownerAccountId || member.isAdmin) refuse("scoped_rejected");
      member.isAdmin = true;
      return spaceOperation(space, "admin");
    },
    scoped_remove_admin(args) {
      const space = context.memberSpace(args.spaceId);
      context.requireOwner(space);
      const member = subject(space, args.accountId);
      if (!member.isAdmin) refuse("scoped_not_found");
      member.isAdmin = false;
      context.invalidate(scope.space(space.spaceId));
      return { operationIds: [context.nextId("admin-removal")] };
    },
    // ADR 0063: the owner offers the Space to a current member; one offer stays open at a time.
    scoped_offer_ownership(args) {
      const space = context.memberSpace(args.spaceId);
      const local = context.localAccountId();
      if (space.ownerAccountId !== local) refuse("scoped_ownership_offer_not_owner");
      if (args.accountId === local) refuse("scoped_ownership_offer_self");
      const member = subject(space, args.accountId);
      space.ownershipOffers = space.ownershipOffers.filter(
        (offer) => offer.offeringAccountId !== local,
      );
      const offerId = context.nextId("ownership-offer");
      space.ownershipOffers.push({
        offerId,
        offeringAccountId: local,
        heirAccountId: member.accountId,
      });
      // An heir that is no Admin is appointed one first (ADR 0063).
      member.isAdmin = true;
      context.invalidate(scope.spaceList(), scope.space(space.spaceId));
      return { operationId: offerId };
    },
    // ADR 0063: the heir accepts the open offer and becomes the owner.
    scoped_accept_ownership(args) {
      const space = context.memberSpace(args.spaceId);
      const local = context.localAccountId();
      const offer = space.ownershipOffers.find(
        (candidate) => candidate.offerId === args.offerId && candidate.heirAccountId === local,
      );
      if (offer === undefined) refuse("scoped_ownership_offer_closed");
      space.ownershipOffers = space.ownershipOffers.filter((candidate) => candidate !== offer);
      space.ownerAccountId = local;
      context.invalidate(scope.spaceList(), scope.space(space.spaceId));
      return { operationId: context.nextId("ownership-accepted") };
    },
    // ADR 0063: either side closes an open offer (withdraw, decline or step back).
    scoped_close_ownership_offer(args) {
      const space = context.memberSpace(args.spaceId);
      const local = context.localAccountId();
      const offer = space.ownershipOffers.find(
        (candidate) =>
          candidate.offerId === args.offerId &&
          (candidate.offeringAccountId === local || candidate.heirAccountId === local),
      );
      if (offer === undefined) refuse("scoped_ownership_offer_closed");
      space.ownershipOffers = space.ownershipOffers.filter((candidate) => candidate !== offer);
      context.invalidate(scope.spaceList(), scope.space(space.spaceId));
      return { operationId: context.nextId("ownership-offer-closed") };
    },
    scoped_space_moderation(args) {
      const space = context.memberSpace(args.spaceId);
      const held = permissionsOf(space, context.localAccountId());
      const canUnban = held.includes("unban");
      const canPurge = held.includes("delete_others_messages");
      return {
        canKick: held.includes("kick"),
        canBan: held.includes("ban"),
        canUnban,
        canLeave: space.ownerAccountId !== context.localAccountId(),
        canPurge,
        canPrune: canPurge && held.includes("manage_channels"),
        canSetNewMemberWait: held.includes("manage_space"),
        newMemberWaitMinutes: space.newMemberWaitMinutes ?? 0,
        canTimeOut: held.includes("moderate_members"),
        canSetJoinGuard: held.includes("manage_space"),
        lockdown: space.lockdown ?? false,
        joinMaxJoins: space.joinMaxJoins ?? 0,
        joinPerMinutes: space.joinPerMinutes ?? 0,
        timedOut: (space.timeouts ?? []).filter((timeout) => timeout.untilMs > Date.now()),
      };
    },
    // 0.0.1 test #93: the banned accounts, apart from the member list; ban or unban permission.
    scoped_space_bans(args) {
      const space = context.memberSpace(args.spaceId);
      const held = permissionsOf(space, context.localAccountId());
      if (!held.includes("ban") && !held.includes("unban")) refuse("scoped_rejected");
      return {
        bans: [...space.bans]
          .sort((left, right) => left.accountId.localeCompare(right.accountId))
          .map((ban) => ({
            accountId: ban.accountId,
            banOperationIds: [...ban.banOperationIds],
            bannedAtMs: ban.bannedAtMs ?? null,
            bannedByAccountId: ban.bannedByAccountId ?? null,
          })),
      };
    },
    // Preview only: `count` more banned accounts (the first ones are `accountIds`, which may be
    // known people), banned by the owner at spread-out times.
    preview_seed_bans(args) {
      const space = context.memberSpace(args.spaceId);
      const ids = [...(args.accountIds ?? [])];
      for (let index = ids.length; index < args.count; index += 1) ids.push(hexId(`ban-seed:${space.spaceId}:${index}`));
      ids.forEach((accountId, index) => {
        if (space.bans.some((ban) => ban.accountId === accountId)) return;
        space.bans.push({
          accountId,
          banOperationIds: [hexId(`ban-op:${accountId}`)],
          bannedAtMs: Date.now() - (index + 1) * 3_600_000 * 7,
          bannedByAccountId: index % 5 === 4 ? null : space.ownerAccountId,
        });
      });
      context.invalidate(scope.space(space.spaceId));
      return null;
    },
    // Labelled in-memory preview: no signed governance history is invented.
    scoped_moderation_log(args) {
      const space = context.memberSpace(args.spaceId);
      const held = permissionsOf(space, context.localAccountId());
      if (!["delete_others_messages", "kick", "ban", "unban", "moderate_messages", "moderate_members"].some((bit) => held.includes(bit))) {
        refuse("scoped_rejected");
      }
      if (args.cursor !== null) refuse("scoped_invalid_input");
      return { accountId: context.localAccountId(), localDeviceId: context.localDeviceId(),
        localDeviceGeneration: context.world.snapshot.account.deviceGeneration,
        spaceId: space.spaceId, capturedAtMs: Date.now(), rows: [], partial: false, nextCursor: null };
    },
    scoped_kick_member(args) {
      const space = moderationTarget(args, "kick");
      subject(space, args.accountId);
      removeMember(space, args.accountId);
      return spaceOperation(space, "kick");
    },
    scoped_ban_member(args) {
      const space = moderationTarget(args, "ban");
      subject(space, args.accountId);
      if (space.bans.some((ban) => ban.accountId === args.accountId)) refuse("scoped_rejected");
      const response = spaceOperation(space, "ban");
      space.bans.push({
        accountId: args.accountId,
        banOperationIds: [response.operationId],
        bannedAtMs: Date.now(),
        bannedByAccountId: context.localAccountId(),
      });
      removeMember(space, args.accountId);
      return response;
    },
    // Moderation pack: a timeout, the join guard, and the mass removal with its raid shortcut.
    scoped_time_out_member(args) {
      const space = moderationTarget(args, "moderate_members");
      subject(space, args.accountId);
      space.timeouts = (space.timeouts ?? []).filter((timeout) => timeout.accountId !== args.accountId);
      if (args.durationMs !== null) {
        space.timeouts.push({ accountId: args.accountId, untilMs: Date.now() + args.durationMs });
      }
      return spaceOperation(space, "timeout");
    },
    scoped_set_join_guard(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_space");
      space.lockdown = args.lockdown;
      space.joinMaxJoins = args.maxJoins;
      space.joinPerMinutes = args.perMinutes;
      return spaceOperation(space, "join-guard");
    },
    // A fixture Space records no join times: nobody joined recently.
    scoped_recent_joins(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "ban");
      return { accountIds: [] };
    },
    scoped_mass_deny(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, args.action === "ban" ? "ban" : "kick");
      const denied = [];
      const skipped = [];
      for (const accountId of args.accountIds) {
        if (accountId === space.ownerAccountId) skipped.push({ accountId, reason: "privileged" });
        else if (accountId === context.localAccountId()) skipped.push({ accountId, reason: "notAllowed" });
        else if (!space.members.some((member) => member.accountId === accountId)) skipped.push({ accountId, reason: "notMember" });
        else if (args.action === "ban" && space.bans.some((ban) => ban.accountId === accountId)) skipped.push({ accountId, reason: "alreadyBanned" });
        else {
          if (args.action === "ban") {
            space.bans.push({
              accountId,
              banOperationIds: [context.nextId("ban")],
              bannedAtMs: Date.now(),
              bannedByAccountId: context.localAccountId(),
            });
          }
          removeMember(space, accountId);
          denied.push(accountId);
        }
      }
      context.invalidate(scope.space(space.spaceId));
      return { denied, skipped };
    },
    scoped_purge_member(args) {
      const space = moderationTarget(args, "delete_others_messages");
      return spaceOperation(space, "purge");
    },
    scoped_purge_preview(args) {
      moderationTarget(args, "delete_others_messages");
      return { messages: 0, capped: false };
    },
    scoped_prune_preview(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_channels");
      return { messages: 0, attachments: 0, oldestAtMs: null, capped: false };
    },
    scoped_prune_content(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_channels");
      context.requirePermission(space, "delete_others_messages");
      context.invalidate(scope.space(space.spaceId));
      return { operationIds: space.channels.map(() => context.nextId("prune")) };
    },
    scoped_set_slow_mode(args) {
      const { space, channel } = accessChannel(args);
      channel.slowModeSeconds = args.seconds;
      context.invalidate(scope.channel(space.spaceId, channel.channelId), scope.space(space.spaceId));
      return { operationId: context.nextId("slow-mode") };
    },
    scoped_set_new_member_wait(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_space");
      space.newMemberWaitMinutes = args.minutes;
      return spaceOperation(space, "new-member-wait");
    },
    scoped_send_pacing(args) {
      const space = context.memberSpace(args.spaceId);
      const channel = context.channel(space, args.channelId);
      const held = permissionsOf(space, context.localAccountId());
      return {
        slowModeSeconds: channel.slowModeSeconds ?? 0,
        newMemberWaitMinutes: space.newMemberWaitMinutes ?? 0,
        exempt: space.newcomerUntilMs === undefined && (held.includes("delete_others_messages") || held.includes("moderate_messages")),
        wait: null,
        newcomerUntilMs: space.newcomerUntilMs !== undefined && space.newcomerUntilMs > Date.now() ? space.newcomerUntilMs : null,
      };
    },
    // Preview only (#56 walks): this device is a newcomer in the Space until `untilMs`.
    preview_set_newcomer(args) {
      const space = context.memberSpace(args.spaceId);
      space.newcomerUntilMs = args.untilMs;
      context.invalidate(scope.space(space.spaceId));
      return null;
    },
    scoped_unban_member(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "unban");
      const before = space.bans.length;
      space.bans = space.bans.filter((ban) => ban.accountId !== args.accountId);
      if (space.bans.length === before) refuse("scoped_not_found");
      return spaceOperation(space, "unban");
    },
    scoped_leave_space(args) {
      const space = context.memberSpace(args.spaceId);
      if (space.ownerAccountId === context.localAccountId()) refuse("scoped_rejected");
      removeMember(space, context.localAccountId());
      if (state.voice.channel?.spaceId === space.spaceId) {
        state.voice.channel = null;
        context.emit(VOICE_CHANGED_EVENT, { kind: "state" });
      }
      context.invalidate(scope.spaceList(), scope.space(space.spaceId));
      return { operationId: context.nextId("leave") };
    },
    scoped_channel_access(args) {
      const { channel } = accessChannel(args);
      return {
        grants: [...channel.grants]
          .sort((left, right) => (left.grantId < right.grantId ? -1 : 1))
          .map((grant) => structuredClone(grant)),
      };
    },
    scoped_grant_channel_access(args) {
      const { space, channel } = accessChannel(args);
      const grantee = args.grantee;
      if (grantee.kind === "role") role(space, grantee.roleId);
      if (grantee.kind === "member") {
        const member = subject(space, grantee.accountId);
        if (member.membershipOperationId !== grantee.membershipOperationId) {
          refuse("scoped_not_member");
        }
      }
      if (channel.grants.some((grant) => sameGrantee(grant.grantee, grantee))) {
        refuse("scoped_rejected");
      }
      const grantId = context.nextId("grant");
      channel.grants.push({ grantId, grantee: structuredClone(grantee), mode: args.mode });
      context.invalidate(
        scope.channel(space.spaceId, channel.channelId),
        scope.space(space.spaceId),
      );
      return { operationId: grantId };
    },
    scoped_replace_channel_access(args) {
      const { space, channel } = accessChannel(args);
      const grant = channel.grants.find(grant => grant.grantId === args.grantId);
      if (!grant) refuse("scoped_not_found");
      const local = findMember(space, context.localAccountId());
      const reaches = ({ grantee }) => grantee.kind === "everyone" ||
        (grantee.kind === "role" && local.roleIds.includes(grantee.roleId)) ||
        (grantee.kind === "member" && grantee.accountId === local.accountId && grantee.membershipOperationId === local.membershipOperationId);
      if (space.ownerAccountId !== local.accountId && !local.isAdmin &&
        !channel.grants.some(other => other.grantId !== args.grantId && reaches(other))) refuse("scoped_no_channel_access");
      const grantId = context.nextId("grant");
      channel.grants = channel.grants.map(other => other === grant ? { ...grant, grantId, mode: args.mode } : other);
      context.invalidate(scope.channel(space.spaceId, channel.channelId), scope.space(space.spaceId));
      return { operationId: grantId };
    },
    scoped_revoke_channel_access(args) {
      const { space, channel } = accessChannel(args);
      const before = channel.grants.length;
      channel.grants = channel.grants.filter((grant) => grant.grantId !== args.grantId);
      if (channel.grants.length === before) refuse("scoped_not_found");
      context.invalidate(
        scope.channel(space.spaceId, channel.channelId),
        scope.space(space.spaceId),
      );
      return { operationId: context.nextId("revoke") };
    },
    scoped_channel_permissions(args) {
      const space = context.memberSpace(args.spaceId);
      const channel = context.channel(space, args.channelId);
      const overrides = effectiveOverrides(space, channel);
      return {
        permissions: heldWith(space, context.localAccountId(), overrides),
        everyone: named(space.defaultPermissions),
        overrides: structuredClone(overrides),
        synced: channelSynced(space, channel),
        categoryId: categoryOf(space, channel)?.categoryId ?? null,
        source: sourceOf(space, channel),
      };
    },
    scoped_category_permissions(args) {
      const space = context.memberSpace(args.spaceId);
      const category = categoryRecord(space, args.categoryId);
      const overrides = layersOf(category);
      return {
        permissions: heldWith(space, context.localAccountId(), overrides),
        everyone: named(space.defaultPermissions),
        overrides: structuredClone(overrides),
      };
    },
    scoped_set_channel_permission_override(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_roles");
      const channel = context.channel(space, args.channelId);
      const layer = overrideLayer(space, args);
      // A synced channel first takes a copy of its category's layers (as Discord does).
      const base = structuredClone(effectiveOverrides(space, channel));
      channel.permissionSource = null;
      channel.permissionOverrides = [
        ...base.filter((override) => !sameTarget(override.target, args.target)),
        layer,
      ];
      context.invalidate(
        scope.channel(space.spaceId, channel.channelId),
        scope.space(space.spaceId),
      );
      return { operationId: context.nextId("permission-override") };
    },
    scoped_set_category_permission_override(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_roles");
      const category = categoryRecord(space, args.categoryId);
      const layer = overrideLayer(space, args);
      categoryLayers.set(category.categoryId, [
        ...layersOf(category).filter((override) => !sameTarget(override.target, args.target)),
        layer,
      ]);
      context.invalidate(scope.space(space.spaceId));
      return { operationId: context.nextId("category-permission-override") };
    },
    scoped_sync_channel_permissions(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_roles");
      const channel = context.channel(space, args.channelId);
      const category = categoryOf(space, channel);
      if (category === null) refuse("scoped_rejected");
      channel.permissionSource = { categoryId: category.categoryId, name: category.name };
      channel.permissionOverrides = [];
      context.invalidate(
        scope.channel(space.spaceId, channel.channelId),
        scope.space(space.spaceId),
      );
      return { operationId: context.nextId("permission-sync") };
    },
    scoped_keep_own_channel_permissions(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_roles");
      const channel = context.channel(space, args.channelId);
      if (channel.permissionSource == null) refuse("scoped_rejected");
      channel.permissionOverrides = structuredClone(effectiveOverrides(space, channel));
      channel.permissionSource = null;
      context.invalidate(
        scope.channel(space.spaceId, channel.channelId),
        scope.space(space.spaceId),
      );
      return { operationId: context.nextId("permission-keep-own") };
    },
    scoped_history_policy(args) {
      return { policy: context.memberSpace(args.spaceId).historyPolicy };
    },
    scoped_space_relays(args) {
      const space = context.memberSpace(args.spaceId);
      return { relays: [...(space.relays ?? [])], trust: relayTrust(space) };
    },
    // #197: the live state this device already knows for the Space's pins, never a dial.
    scoped_space_relay_status(args) {
      const space = context.memberSpace(args.spaceId);
      return {
        relays: (space.relays ?? []).map((url) => {
          const connection = LIVE_SPACE_RELAYS.get(new URL(url).href);
          return connection === undefined
            ? { url, trusted: false }
            : { url, trusted: true, connection };
        }),
      };
    },
    // R7-4: the device-local trust of the relays a Space pinned when the user trusted it.
    scoped_set_space_relay_trust(args) {
      const space = context.memberSpace(args.spaceId);
      if (typeof args.trusted !== "boolean" || !Array.isArray(args.relays)) refuse("scoped_invalid_input");
      const pinned = space.relays ?? [];
      if (args.trusted) {
        if (pinned.length === 0) refuse("scoped_invalid_input");
        if ([...args.relays].sort().join("\n") !== [...pinned].sort().join("\n")) refuse("scoped_action_changed");
        space.trustedRelays = [...pinned];
      } else {
        delete space.trustedRelays;
      }
      return { relays: [...pinned], trust: relayTrust(space) };
    },
    scoped_set_space_relays(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_space");
      if (!Array.isArray(args.relays) || args.relays.length > 3) refuse("scoped_invalid_input");
      try {
        const canonical = args.relays.map((value) => {
          const url = new URL(value);
          if (url.protocol !== "https:" || url.pathname !== "/" || url.search || url.hash ||
              url.username || url.password || value.includes("@") || value.trim() !== value) throw new Error("invalid");
          return url.href;
        });
        if (new Set(canonical).size !== canonical.length) throw new Error("duplicate");
      } catch { refuse("scoped_invalid_input"); }
      space.relays = [...args.relays];
      return spaceOperation(space, "space-relays");
    },
    scoped_set_history_policy(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_space");
      if (args.policy !== "all_retained" && args.policy !== "from_grant") {
        refuse("scoped_invalid_input");
      }
      space.historyPolicy = args.policy;
      return spaceOperation(space, "history-policy");
    },
  };
}
