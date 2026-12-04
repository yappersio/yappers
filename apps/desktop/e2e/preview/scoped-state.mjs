// The scoped backend's in-memory state and the views every response is built
// from. `buildSpaceState` turns a declarative fixture (fixtures/spaces.mjs)
// into mutable records; the view functions answer, from those records, what
// the local account sees -- its permissions, the channels it reads and how,
// and every DTO exactly as the Tauri commands shape it.

import { avatarImage, avatarSvg } from "./fixtures/avatars.mjs";
import { coverImage, coverSummary } from "./fixtures/covers.mjs";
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
  "attach_files",
  "ban",
  "create_threads",
  "delete_others_messages",
  "edit_info",
  "install_app",
  "invite",
  "join_voice",
  "kick",
  "manage_channels",
  "manage_expressions",
  "manage_roles",
  "manage_sounds",
  "manage_space",
  "manage_threads",
  "mirror_space",
  "moderate_members",
  "moderate_messages",
  "pin_messages",
  "send_in_threads",
  "send_message",
  "speak",
  "stream",
  "unban",
  "use_soundboard",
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

/** `extra.reactions`' fixture shorthand `[emoji, count, reactedByMe?]` as the wire shape, first-reaction order preserved. */
function reactionRecords(reactions) {
  return reactions.map(([emoji, count, reactedByMe]) => ({
    emoji,
    count,
    reactedByMe: reactedByMe === true,
  }));
}

export function messageRecord(spaceKey, channelKey, localKey, index, entry) {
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
            gif: extra.gif ?? null,
            gifInvalid: extra.gifInvalid === true,
            sticker: extra.sticker ?? null,
          },
    delivery: author === localKey ? (extra.delivery ?? "delivered") : null,
    reactions: reactionRecords(extra.reactions ?? []),
    ...(extra.poll === undefined ? {} : { poll: extra.poll }),
    pinned: extra.pinned === true,
    blockedAuthor: extra.blockedAuthor === true,
    replyTo: null,
    review: null,
    newcomer: extra.newcomer === true, roleMention: extra.roleMention === true,
    ...(extra.forwarded === true ? { forwarded: true } : {}),
    ...(extra.mentions === undefined ? {} : { references: memberReferences(text, extra.mentions) }),
  };
}

/** #220 member references for `[memberKey, written]` pairs, spans of `text` in UTF-16 units. */
function memberReferences(text, mentions) {
  return mentions.map(([member, written]) => {
    const start = text.indexOf(written);
    if (start < 0) throw new Error(`fixture mention ${written} is not in "${text}"`);
    return { start, end: start + written.length, kind: "member", id: accountId(member) };
  });
}

/** The first line of a message's text, at most 120 characters (`REPLY_EXCERPT_CHARS`). */
/** The expression kind a reply quote shows for available `content`, `null` for plain text. */
export function expressionOf(content) {
  if (content.gif !== null || content.gifInvalid === true) return "gif";
  return content.sticker !== null ? "sticker" : null;
}

function replyExcerpt(text) {
  return [...(text ?? "").split("\n")[0]].slice(0, 120).join("");
}

/**
 * Fills each message's `replyTo` from its fixture's `extra.replyTo` (test round 1, T20): the index
 * of an earlier message of the channel (deleted or available as that message stands), or
 * `"missing"` for one this device does not hold. Resolved as the backend does, from the target as
 * it is now.
 */
export function withReplies(records, entries, localKey) {
  records.forEach((record, index) => {
    const wanted = entries[index][3]?.replyTo;
    if (wanted === undefined) return;
    if (wanted === "missing") {
      record.replyTo = {
        targetOperationId: hexId(`operation:missing:${record.messageId}`),
        state: "missing",
        authorAccountId: null,
        authorDisplayName: null,
        excerpt: null,
        hasAttachments: false,
        mentionsReader: false,
        expression: null,
      };
      return;
    }
    const target = records[wanted];
    const deleted = target.content.kind !== "available";
    record.replyTo = {
      targetOperationId: target.createOperationId,
      state: deleted ? "deleted" : "available",
      authorAccountId: target.authorAccountId,
      authorDisplayName: null,
      excerpt: deleted ? null : replyExcerpt(target.content.text),
      hasAttachments: !deleted && target.content.attachments.length > 0,
      mentionsReader:
        target.authorAccountId === accountId(localKey) &&
        record.authorAccountId !== accountId(localKey),
      // A quoted GIF or sticker shows as its kind, never as its text.
      expression: deleted ? null : expressionOf(target.content),
    };
  });
  return records;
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
    // `deviceKey`: another device of the same account (the local account's laptop in a call).
    deviceId: deviceId(flags.deviceKey ?? personKey),
    muted: flags.muted === true,
    deafened: flags.deafened === true,
    sinceMs,
    via: flags.via ?? null,
    // A mockup's own round trip (direct or relayed), seeded in ms; null
    // falls back to `liveSessionLink`'s own deterministic-but-arbitrary
    // reading, below.
    rttMs: flags.rttMs ?? null,
  };
}

/** A fixture join link's record id, by its Space and the member who made it. */
function joinLinkId(spaceKey, creator) {
  return hexId(`join-link:${spaceKey}:${creator}`);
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
      topic: channel.topic ?? null,
      // A fixture cover (fixtures/covers.mjs): its summary and image, for the channel header.
      cover: channel.cover === undefined ? null : coverSummary(channel.cover, hexId(`cover:${key}:${channel.key}`)),
      coverImage: channel.cover === undefined ? null : coverImage(channel.cover),
      grants: grantsForAccess(fixtureAccess(key, channel.access), nextGrantId),
      unreadCount: channel.unread ?? 0,
      // SEC-1: a fixture may carry the removed-member notice explicitly.
      removedMemberMayRead: channel.removedMemberMayRead === true,
      olderUnloaded: false,
      messages: withReplies(
        (spec.messages[channel.key] ?? []).map((entry, index) =>
          messageRecord(key, channel.key, localKey, index, entry),
        ),
        spec.messages[channel.key] ?? [],
        localKey,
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
    // The Space banner (fixtures/covers.mjs); `null` for none.
    banner: spec.banner === undefined ? null : coverSummary(spec.banner, hexId(`banner:${key}`)),
    bannerImage: spec.banner === undefined ? null : coverImage(spec.banner),
    // Set only by `scoped_delete_space`; no fixture starts pre-archived.
    archived: false,
    joinPolicy: spec.joinPolicy,
    historyPolicy: spec.historyPolicy,
    relays: [...(spec.relays ?? [])],
    defaultPermissions: [...DEFAULT_PERMISSIONS],
    roles: spec.roles.map((role) => ({
      roleId: roleId(key, role.key),
      name: role.name,
      permissions: [...role.permissions],
      color: role.color ?? null, badge: role.badge ?? null, hoist: role.hoist === true,
    })),
    members: spec.members.map((person) => ({
      accountId: accountId(person),
      // The name a member signed for this Space, where a fixture gives one (`memberNames`).
      ...(spec.memberNames?.[person] === undefined ? {} : { searchName: spec.memberNames[person] }),
      membershipOperationId: membershipId(key, person),
      isAdmin: spec.admins.includes(person),
      automated: spec.bots?.includes(person) === true,
      ...(spec.botCommands?.[person] === undefined ? {} : { commands: spec.botCommands[person] }),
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
    // A scripted presence (fixtures/link-maps.mjs), by account id; `null`: derived (`spacePresenceMember`).
    presence:
      spec.presence === undefined
        ? null
        : {
            rest: spec.presence.rest,
            people: Object.fromEntries(
              Object.entries(spec.presence.people).map(([person, entry]) => [accountId(person), entry]),
            ),
          },
    // Signed join links a member made (6e E1); a request names the one it came through by its maker.
    joinLinks: (spec.joinLinks ?? []).map((link) => ({
      linkOperationId: joinLinkId(key, link.creator),
      creatorAccountId: accountId(link.creator),
      createdAtMs: minutesAgo(link.minutes),
      expiresAtMs: null,
      maxUses: null,
      uses: link.uses,
      requiresApproval: true,
      admits: true,
      own: link.creator === localKey,
    })),
    joinRequests: spec.joinRequests.map(([person, displayName, minutes, note = null, linkCreator = null]) => ({
      requesterAccountId: accountId(person),
      linkOperationId: linkCreator === null ? null : joinLinkId(key, linkCreator),
      displayName,
      note,
      requestedAtMs: minutesAgo(minutes),
    })),
    invites: [],
    // ADR 0063: the Space's open ownership offers, empty unless a scenario seeds one.
    ownershipOffers: [],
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

// `spaceSummary` and `channelSummary` answer exactly the fields
// `ScopedSpaceSummaryDto`/`ScopedChannelSummaryDto` carry
// (`src/bridge/scopedSpacesBridge.ts`'s `parseScopedSpaceSummary`/
// `parseScopedChannelSummary`, both strict: an extra key throws "shape is
// invalid", not just drops it) -- including `archived` and `topic`/
// `pinnedCount` (ADR 0055 plan slices S41d and S42d, master's wave B2),
// folded straight from `space.archived`/`channel.topic` and the channel's
// own pinned messages.

export function spaceSummary(space, account) {
  return {
    spaceId: space.spaceId,
    // The current name: a rename mutates `space.name` in place, so this
    // summary reflects it from the very next read (S41).
    name: space.name,
    ownerAccountId: space.ownerAccountId,
    isOwner: space.ownerAccountId === account,
    isMember: findMember(space, account) !== null,
    permissions: permissionsOf(space, account),
    isAdmin: findMember(space, account)?.isAdmin === true,
    channelCount: listedChannels(space, account).length,
    avatar: space.avatar === null ? null : { ...space.avatar },
    ...(space.banner === null || space.banner === undefined ? {} : { banner: { ...space.banner } }),
    archived: space.archived === true,
    keysNeedUpdate: space.keysNeedUpdate === true,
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
    topic: channel.topic,
    // Test round 1, T10: a fixture channel names no icon.
    icon: channel.icon ?? null,
    pinnedCount: pinnedCountOf(channel),
    ...(channel.cover === null || channel.cover === undefined ? {} : { cover: { ...channel.cover } }),
    // SEC-1: a fixture may carry the flag explicitly; every other channel is quiet.
    removedMemberMayRead: channel.removedMemberMayRead === true,
    // #214: a voice or app channel's own chat, while it names a text channel of the Space.
    ...(typeof channel.chatChannelId === "string"
      && space.channels.some((other) => other.channelId === channel.chatChannelId && other.channelType === "text")
      ? { chatChannelId: channel.chatChannelId }
      : {}),
  };
}

/** A channel's pinned-message count: derived from the messages themselves, never stored twice. */
export function pinnedCountOf(channel) {
  return channel.messages.filter((message) => message.pinned === true).length;
}

/**
 * A member row as `scoped_space_members_page` answers it. `photos` is the world's profile photos by
 * account id (fixtures/people.mjs's `previewPhotos`): a member with one states it and the
 * revision of the card it came with (test round 1, T9); the others state no photo, and no card
 * revision either, as a member whose card this device does not hold yet.
 */
export function memberView(space, member, account, photos = {}) {
  const photo = photos[member.accountId];
  return {
    accountId: member.accountId,
    isOwner: space.ownerAccountId === member.accountId,
    isLocal: member.accountId === account,
    // A padded preview member (`preview_pad_members`) signs a name of its own.
    displayName: member.searchName ?? null,
    membershipOperationId: member.membershipOperationId,
    isAdmin: member.isAdmin,
    roleIds: [...member.roleIds],
    hasAvatar: photo !== undefined,
    photoHash: null,
    profileRevision: photo === undefined ? null : photo.revision,
    // A preview member may run as a bot (docs/design/bot-accounts.md).
    automated: member.automated === true,
  };
}

/** A small deterministic value from a readable label (`ids.mjs`'s own approach): the same label answers the same on every run. */
function presenceSeed(label) {
  return Number.parseInt(hexId(label).slice(0, 8), 16);
}

/**
 * This device's live session with `account` in `space`, or `null`. The mock
 * models exactly one kind of session -- the Space's own connected voice
 * channel -- so a member shows a link only while sharing it with this
 * device, and never while that join is still dialing (`scoped-voice.mjs`'s
 * own `linking` flag).
 */
function liveSessionLink(space, account, voice) {
  const joined = voice.channel;
  if (joined === null || joined.spaceId !== space.spaceId || voice.linking === true) return null;
  const channel = space.channels.find((candidate) => candidate.channelId === joined.channelId);
  const participant = channel?.participants.find((candidate) => candidate.accountId === account);
  if (participant === undefined) return null;
  // A relay path can still be timed (only which relay server would be
  // dishonest to name, not how long the round trip took): a mockup's own
  // seeded `rttMs` shows there when the fixture gives one, same as direct.
  if (participant.via === "relayed") return { path: "relayed", rttMs: participant.rttMs ?? null };
  // Direct without a seeded rtt: a plausible, deterministic reading, never a
  // real measurement.
  const rttMs = participant.rttMs ?? 12 + (presenceSeed(`presence:rtt:${space.spaceId}:${account}`) % 70);
  return { path: "direct", rttMs };
}

/**
 * One member's `scoped_space_presence` row: derived from membership and the current voice session,
 * never stored -- unless the Space scripts its presence (fixtures/link-maps.mjs), which then answers
 * for every member but the local account.
 */
export function spacePresenceMember(space, member, account, voice) {
  if (member.accountId === account) {
    return { accountId: account, online: true, lastSeenMs: null, link: null };
  }
  if (space.presence !== null) {
    const scripted = space.presence.people[member.accountId] ?? space.presence.rest;
    return {
      accountId: member.accountId,
      online: scripted.online,
      lastSeenMs: scripted.online ? null : minutesAgo(scripted.seenMinutes ?? 45),
      link: scripted.online && scripted.link ? { ...scripted.link } : null,
      ...(scripted.online && scripted.activity
        ? { activity: { startedAtMs: null, ...scripted.activity } }
        : {}),
    };
  }
  const link = liveSessionLink(space, member.accountId, voice);
  const online =
    link !== null ||
    presenceSeed(`presence:online:${space.spaceId}:${member.accountId}`) % 5 !== 0;
  const lastSeenMinutes =
    5 + (presenceSeed(`presence:seen:${space.spaceId}:${member.accountId}`) % (72 * 60));
  return {
    accountId: member.accountId,
    online,
    lastSeenMs: online ? null : minutesAgo(lastSeenMinutes),
    link,
  };
}
