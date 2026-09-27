// The scoped backend's in-memory state and the views every response is built
// from. `buildSpaceState` turns a declarative fixture (fixtures/spaces.mjs)
// into mutable records; the view functions answer, from those records, what
// the local account sees -- its permissions, the channels it reads and how,
// and every DTO exactly as the Tauri commands shape it.

import { avatarImage, avatarSvg } from "./fixtures/avatars.mjs";
import { DEFAULT_PERMISSIONS } from "./fixtures/spaces.mjs";
import {
  accountId,
  categoryId,
  channelId,
  deviceId,
  hexId,
  membershipId,
  minutesAgo,
  roleId,
  spaceId,
} from "./ids.mjs";

/** Every assignable permission, ascending (`SCOPED_PERMISSIONS` in `scopedValidation.ts`). */
export const ALL_PERMISSIONS = [
  "add_reactions",
  "ban",
  "delete_others_messages",
  "invite",
  "join_voice",
  "kick",
  "manage_channels",
  "manage_roles",
  "manage_space",
  "send_message",
  "speak",
  "unban",
  "view_channel",
];

/** Bytes the fixtures add on top of a file's plaintext for its sealed ciphertext. */
export const CIPHERTEXT_OVERHEAD_BYTES = 1_072;

function attachmentRecord(label, spec) {
  return {
    originOperationId: hexId(`attachment:${label}`),
    fileName: spec.file,
    mediaType: spec.type,
    ciphertextBytes: spec.bytes + CIPHERTEXT_OVERHEAD_BYTES,
    plaintextBytes: spec.bytes,
    state: spec.state,
  };
}

function messageRecord(spaceKey, channelKey, localKey, index, entry) {
  const [author, minutes, text, extra = {}] = entry;
  const label = `${spaceKey}:${channelKey}:${index}`;
  return {
    messageId: hexId(`message:${label}`),
    createOperationId: hexId(`operation:${label}`),
    authorAccountId: accountId(author),
    authorDeviceId: deviceId(author),
    createdAtMs: minutesAgo(minutes),
    edited: extra.edited === true,
    content:
      extra.content !== undefined
        ? { kind: extra.content }
        : {
            kind: "available",
            text,
            attachments: (extra.attachments ?? []).map((spec, attachmentIndex) =>
              attachmentRecord(`${label}:${attachmentIndex}`, spec),
            ),
          },
    delivery: author === localKey ? (extra.delivery ?? "delivered") : null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
  };
}

function granteeFromLabel(spaceKey, label) {
  const [kind, key] = label.split(":");
  return kind === "role"
    ? { kind: "role", roleId: roleId(spaceKey, key) }
    : {
        kind: "member",
        accountId: accountId(key),
        membershipOperationId: membershipId(spaceKey, key),
      };
}

/** The live grants an access choice (`ScopedChannelAccessChoice`, wire shape) stands up for a new channel. */
export function grantsForAccess(access, nextGrantId) {
  const everyone = { kind: "everyone" };
  switch (access.kind) {
    case "private":
      return access.grantees.map((grantee) => ({
        grantId: nextGrantId(),
        grantee,
        mode: "read_write",
      }));
    case "announcement":
      return [
        { grantId: nextGrantId(), grantee: everyone, mode: "read_only" },
        ...access.writers.map((grantee) => ({
          grantId: nextGrantId(),
          grantee,
          mode: "read_write",
        })),
      ];
    default:
      return [{ grantId: nextGrantId(), grantee: everyone, mode: "read_write" }];
  }
}

function fixtureAccess(spaceKey, access) {
  switch (access.kind) {
    case "private":
      return {
        kind: "private",
        grantees: access.grantees.map((label) => granteeFromLabel(spaceKey, label)),
      };
    case "announcement":
      return {
        kind: "announcement",
        writers: access.writers.map((label) => granteeFromLabel(spaceKey, label)),
      };
    default:
      return { kind: "open" };
  }
}

export function participantRecord(personKey, sinceMs, flags) {
  return {
    accountId: accountId(personKey),
    deviceId: deviceId(personKey),
    muted: flags.muted === true,
    deafened: flags.deafened === true,
    sinceMs,
    via: flags.via ?? null,
  };
}

/** One Space's mutable state, built from its fixture; `localKey` names the local account's person key. */
export function buildSpaceState(spec, localKey) {
  const key = spec.key;
  const channels = spec.channels.map((channel) => {
    let grantCounter = 0;
    const nextGrantId = () => {
      grantCounter += 1;
      return hexId(`grant:${key}:${channel.key}:${grantCounter}`);
    };
    return {
      channelId: channelId(key, channel.key),
      name: channel.name ?? channel.key,
      channelType: channel.type ?? "text",
      categoryId: channel.category === null ? null : categoryId(key, channel.category),
      grants: grantsForAccess(fixtureAccess(key, channel.access), nextGrantId),
      unreadCount: channel.unread ?? 0,
      messages: (spec.messages[channel.key] ?? []).map((entry, index) =>
        messageRecord(key, channel.key, localKey, index, entry),
      ),
      participants: (spec.voice[channel.key] ?? []).map(([person, minutes, flags]) =>
        participantRecord(person, minutesAgo(minutes), flags),
      ),
    };
  });
  return {
    spaceId: spaceId(key),
    name: spec.name,
    ownerAccountId: accountId(spec.owner),
    avatar:
      spec.avatar === null
        ? null
        : {
            operationId: hexId(`avatar:${key}`),
            mediaType: "image/svg+xml",
            pixelWidth: 128,
            pixelHeight: 128,
            encodedBytes: avatarSvg(spec.avatar).length,
            available: spec.avatar.available,
          },
    avatarImage: spec.avatar === null ? null : avatarImage(spec.avatar),
    joinPolicy: spec.joinPolicy,
    historyPolicy: spec.historyPolicy,
    defaultPermissions: [...DEFAULT_PERMISSIONS],
    roles: spec.roles.map((role) => ({
      roleId: roleId(key, role.key),
      name: role.name,
      permissions: [...role.permissions],
    })),
    members: spec.members.map((person) => ({
      accountId: accountId(person),
      membershipOperationId: membershipId(key, person),
      isAdmin: spec.admins.includes(person),
      roleIds: spec.roles
        .filter((role) => role.members.includes(person))
        .map((role) => roleId(key, role.key)),
    })),
    categories: spec.categories.map(([categoryKey, name]) => ({
      categoryId: categoryId(key, categoryKey),
      name,
    })),
    channels,
    bans: spec.bans.map((person) => ({
      accountId: accountId(person),
      banOperationIds: [hexId(`ban:${key}:${person}`)],
    })),
    joinRequests: spec.joinRequests.map(([person, displayName, minutes]) => ({
      requesterAccountId: accountId(person),
      displayName,
      requestedAtMs: minutesAgo(minutes),
    })),
    invites: [],
  };
}

export function findMember(space, account) {
  return space.members.find((member) => member.accountId === account) ?? null;
}

/** Whether `account` holds every permission there is: the owner, or a system Admin. */
function isPrivileged(space, account) {
  return space.ownerAccountId === account || findMember(space, account)?.isAdmin === true;
}

/** `account`'s own permissions, ascending: all for the owner and an Admin, else the defaults united with its roles'. */
export function permissionsOf(space, account) {
  if (isPrivileged(space, account)) return [...ALL_PERMISSIONS];
  const member = findMember(space, account);
  if (member === null) return [];
  const held = new Set(space.defaultPermissions);
  for (const role of space.roles) {
    if (member.roleIds.includes(role.roleId)) {
      for (const permission of role.permissions) held.add(permission);
    }
  }
  return ALL_PERMISSIONS.filter((permission) => held.has(permission));
}

function grantReaches(grant, member) {
  switch (grant.grantee.kind) {
    case "everyone":
      return true;
    case "role":
      return member.roleIds.includes(grant.grantee.roleId);
    default:
      return (
        grant.grantee.accountId === member.accountId &&
        grant.grantee.membershipOperationId === member.membershipOperationId
      );
  }
}

/** How `account` may use `channel`: `read_write`, `read_only`, or `null` when it does not read it. */
export function channelModeFor(space, channel, account) {
  if (isPrivileged(space, account)) return "read_write";
  const member = findMember(space, account);
  if (member === null) return null;
  const reaching = channel.grants.filter((grant) => grantReaches(grant, member));
  if (reaching.length === 0) return null;
  return reaching.some((grant) => grant.mode === "read_write") ? "read_write" : "read_only";
}

export function listedChannels(space, account) {
  return space.channels.filter((channel) => channelModeFor(space, channel, account) !== null);
}

export function spaceSummary(space, account) {
  return {
    spaceId: space.spaceId,
    name: space.name,
    ownerAccountId: space.ownerAccountId,
    isOwner: space.ownerAccountId === account,
    isMember: findMember(space, account) !== null,
    permissions: permissionsOf(space, account),
    isAdmin: findMember(space, account)?.isAdmin === true,
    channelCount: listedChannels(space, account).length,
    avatar: space.avatar === null ? null : { ...space.avatar },
    archived: false,
  };
}

export function channelSummary(space, channel, account) {
  return {
    channelId: channel.channelId,
    name: channel.name,
    mode: channelModeFor(space, channel, account),
    channelType: channel.channelType,
    isPrivate: !channel.grants.some((grant) => grant.grantee.kind === "everyone"),
    unreadCount: channel.unreadCount,
    categoryId: channel.categoryId,
    topic: null,
    pinnedCount: 0,
  };
}

export function memberView(space, member, account) {
  return {
    accountId: member.accountId,
    isOwner: space.ownerAccountId === member.accountId,
    isLocal: member.accountId === account,
    displayName: null,
    membershipOperationId: member.membershipOperationId,
    isAdmin: member.isAdmin,
    roleIds: [...member.roleIds],
  };
}
