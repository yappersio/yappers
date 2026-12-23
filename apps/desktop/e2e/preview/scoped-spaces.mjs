// Spaces, channels, categories, the Space avatar, invites and join requests
// for the scoped preview backend: every `scopedSpacesBridge.ts`,
// `scopedCategoriesBridge.ts` (but search), `scopedAvatarBridge.ts`,
// `scopedInvitesBridge.ts` and `scopedJoinBridge.ts` command.

import { sniffAvatarMediaType } from "./fixtures/avatars.mjs";
import { sniffCoverSize } from "./fixtures/covers.mjs";
import { DEFAULT_PERMISSIONS } from "./fixtures/spaces.mjs";
import { base64UrlFromHex, hexFromBase64Url, hexId } from "./ids.mjs";
import { assertName, refuse, scope, VOICE_CHANGED_EVENT } from "./scoped-context.mjs";
import {
  buildSpaceState,
  channelSummary,
  findMember,
  grantsForAccess,
  listedChannels,
  memberView,
  permissionsOf,
  spacePresenceMember,
  spaceSummary,
} from "./scoped-state.mjs";

const INVITE_LINK_PREFIX = "yapinvite1:";
/** `ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS`: a targeted invite lives thirty days. */
const INVITE_LIFETIME_MS = 30 * 24 * 60 * 60 * 1_000;

/** A targeted invite of the local account, as `space.invites` keeps one. */
export function previewInvite(context, targetAccountId) {
  const issuedAtMs = Date.now();
  return {
    inviteOperationId: context.nextId("invite"),
    targetAccountId,
    issuedAtMs,
    expiresAtMs: issuedAtMs + INVITE_LIFETIME_MS,
    cancelled: false,
  };
}
const JOIN_LINK_PREFIX = "yapjoin1:";
const MAX_SPACE_MEMBERS = 3_000;

function refuseFullSpace(space) {
  if (space.members.length >= MAX_SPACE_MEMBERS) refuse("scoped_space_full");
}

/** `ROOM_CHANNEL_TOPIC_BYTES`: a channel topic is at most this many UTF-8 bytes. */
const TOPIC_MAX_BYTES = 1_024;

/** A channel topic: any string within the byte limit whose only line break is `\n`. */
function assertTopic(value) {
  if (typeof value !== "string") refuse("scoped_invalid_input");
  for (const character of value) {
    if (character !== "\n" && /\p{Cc}/u.test(character)) refuse("scoped_invalid_input");
  }
  if (new TextEncoder().encode(value).byteLength > TOPIC_MAX_BYTES) refuse("scoped_invalid_input");
  return value;
}

/** The Space id a preview link carries, or `null` for text no preview link has. */
function linkSpaceId(linkText, prefix) {
  if (typeof linkText !== "string" || !linkText.startsWith(prefix)) return null;
  return hexFromBase64Url(linkText.slice(prefix.length));
}

export function spaceHandlers(context) {
  const { state } = context;

  // A catalogue/browser specimen of a Space filling between preview and redemption.
  function refuseRacingFullLink(linkText) {
    if (typeof linkText !== "string") return;
    const remote = linkText.toUpperCase().includes("RACEREMOTEFULL");
    if (!remote && !linkText.toUpperCase().includes("RACEFULL")) return;
    state.refusedFullLinks ??= new Set();
    state.refusedFullLinks.add(linkText);
    refuse(remote ? "scoped_rejected" : "scoped_space_full");
  }

  function channelsView(space) {
    const local = context.localAccountId();
    return {
      channels: listedChannels(space, local).map((channel) =>
        channelSummary(space, channel, local),
      ),
      categories: space.categories.map((category) => ({ ...category })),
    };
  }

  function category(space, categoryId) {
    const found = space.categories.find((candidate) => candidate.categoryId === categoryId);
    if (found === undefined) refuse("scoped_not_found");
    return found;
  }

  // A Space banner or a channel cover (`holder.banner`/`holder.cover`): an image sets or replaces it,
  // `null` keeps the image and moves only the focal point; the focal point is a whole percent.
  function writeCover(holder, field, args, kind, ...scopes) {
    const imageField = `${field}Image`;
    if (!Number.isInteger(args.focalX) || args.focalX < 0 || args.focalX > 100
      || !Number.isInteger(args.focalY) || args.focalY < 0 || args.focalY > 100) {
      refuse("scoped_invalid_input");
    }
    if (args.imageBase64 === null) {
      if (holder[field] === null || holder[field] === undefined) refuse("scoped_invalid_input");
    } else if (typeof args.imageBase64 !== "string" || args.imageBase64.length === 0
      || Math.floor((args.imageBase64.length * 3) / 4) > 409_600) {
      refuse("scoped_invalid_input");
    }
    const response = operation(kind, ...scopes);
    if (args.imageBase64 !== null) {
      const mediaType = sniffAvatarMediaType(args.imageBase64);
      const size = sniffCoverSize(args.imageBase64);
      holder[imageField] = { mediaType, ...size, dataBase64: args.imageBase64 };
      holder[field] = {
        mediaType, ...size, encodedBytes: Math.floor((args.imageBase64.length * 3) / 4),
        available: true, focalX: args.focalX, focalY: args.focalY, operationId: response.operationId,
      };
    } else {
      holder[field] = { ...holder[field], focalX: args.focalX, focalY: args.focalY, operationId: response.operationId };
    }
    return response;
  }

  function coverImageOf(holder, field) {
    if (holder[field] === null || holder[field] === undefined) return { image: null };
    if (!holder[field].available) refuse("scoped_not_found");
    return { image: { ...holder[`${field}Image`] } };
  }

  function fetchCoverOf(holder, field) {
    if (holder[field] === null || holder[field] === undefined) refuse("scoped_not_found");
    if (!holder[field].available) {
      if (context.offline) refuse("scoped_network_unavailable");
      holder[field].available = true;
    }
    return { fetched: true };
  }

  function operation(kind, ...scopes) {
    context.invalidate(...scopes);
    return { operationId: context.nextId(kind) };
  }

  function newChannel(name, channelType, access) {
    return {
      channelId: context.nextId("channel"),
      name,
      channelType,
      categoryId: null,
      topic: null,
      icon: null,
      grants: grantsForAccess(access, () => context.nextId("grant")),
      unreadCount: 0,
      messages: [],
      participants: [],
    };
  }

  /** A Space with the local account as owner, no roles, categories or channels yet. */
  function newSpace(name) {
    const local = context.localAccountId();
    return {
      spaceId: context.nextId("space"),
      name,
      ownerAccountId: local,
      avatar: null,
      avatarImage: null,
      banner: null,
      bannerImage: null,
      archived: false,
      joinPolicy: "invite_only",
      historyPolicy: "all_retained",
      relays: [],
      defaultPermissions: [...DEFAULT_PERMISSIONS],
      roles: [],
      members: [
        {
          accountId: local,
          membershipOperationId: context.nextId("membership"),
          isAdmin: false,
          roleIds: [],
        },
      ],
      categories: [],
      channels: [],
      bans: [],
      joinLinks: [],
      joinRequests: [],
      invites: [],
      ownershipOffers: [],
      presence: null,
    };
  }

  /**
   * The channel grants a v1 template channel asks for: everyone reads and
   * writes unless it is read-only for everyone; a private channel opens to
   * the roles it names and gives any other named roles read-only access.
   */
  function templateGrants(channel, roleIds) {
    const grant = (grantee, mode) => ({ grantId: context.nextId("grant"), grantee, mode });
    const roleRef = (name) => ({ kind: "role", roleId: roleIds.get(name) });
    const readOnly = channel.readOnlyFor ?? [];
    const privateTo = channel.privateTo ?? [];
    if (privateTo.length > 0) {
      return [
        ...privateTo.map((name) => grant(roleRef(name), "read_write")),
        ...readOnly.filter((name) => name !== "@everyone").map((name) => grant(roleRef(name), "read_only")),
      ];
    }
    return [
      grant({ kind: "everyone" }, readOnly.includes("@everyone") ? "read_only" : "read_write"),
      ...readOnly.filter((name) => name !== "@everyone").map((name) => grant(roleRef(name), "read_only")),
    ];
  }

  const handlers = {
    scoped_choose_join_history(args) {
      if (!['last_7_days','last_30_days','last_90_days','all'].includes(args.history)) refuse('scoped_invalid_input');
      state.joinHistoryChoices ??= new Map();
      state.joinHistoryChoices.set(args.spaceId,args.history);
      return null;
    },
    // T18: labelled in-memory local summary, distinct from the frozen base Space list DTO.
    scoped_spaces_dashboard() {
      const local = context.localAccountId();
      const fold = (value) => value.normalize("NFD").replace(/\p{M}/gu, "").replace(/ı/gu, "i").toLowerCase().replace(/\s+/gu, " ").trim();
      const localName = fold(context.world.snapshot.account.profile?.displayName ?? "");
      const mentions = (text) => {
        if (localName.length < 2) return false;
        const value = fold(text), needle = `@${localName}`;
        let from = 0;
        for (;;) {
          const at = value.indexOf(needle, from);
          if (at < 0) return false;
          if (!/[\p{L}\p{N}_.]$/u.test(value.slice(0, at)) && !/^[\p{L}\p{N}_]/u.test(value.slice(at + needle.length))) return true;
          from = at + 1;
        }
      };
      const spaces = state.spaces.filter((space) => !space.archived && findMember(space, local) !== null).map((space) => {
        const channels = listedChannels(space, local).map((channel) => {
          const base = channelSummary(space, channel, local);
          const unreadCount = Math.min(100, base.unreadCount);
          const current = [...channel.messages].filter((message) => message.content.kind !== "deleted")
            .sort((a, b) => b.createdAtMs - a.createdAtMs).slice(0, 100);
          const unread = current.slice(0, unreadCount);
          const mentionCount = unread.filter((message) => message.authorAccountId !== local &&
            (message.replyTo?.mentionsReader === true || (message.content.kind === "available" && mentions(message.content.text ?? "")))).length;
          const people = new Map();
          for (const person of channel.participants ?? []) {
            if (findMember(space, person.accountId) === null) continue;
            const held = people.get(person.accountId);
            if (held) { held.muted &&= person.muted; held.deafened &&= person.deafened; }
            else people.set(person.accountId, { accountId: person.accountId, displayName: person.displayName ?? null,
              blocked: person.blocked === true, muted: person.muted, deafened: person.deafened });
          }
          return { channelId: base.channelId, name: base.name, icon: base.icon, isPrivate: base.isPrivate,
            mode: base.mode, channelType: base.channelType, unreadCount, mentionCount,
            mentionsPartial: unreadCount >= 100 || unread.some((message) => ["key_pending", "content_pending"].includes(message.content.kind)),
            lastActivityMs: current[0]?.createdAtMs ?? null, participants: base.channelType === "voice" ? [...people.values()] : [] };
        });
        const activity = channels.flatMap((channel) => channel.lastActivityMs === null ? [] : [channel.lastActivityMs]);
        return { spaceId: space.spaceId, memberCount: space.members.length,
          onlineCount: state.presence.shareStatus ? space.members.filter((member) => spacePresenceMember(space, member, local, state.voice).online).length : null,
          unreadCount: channels.reduce((sum, channel) => sum + channel.unreadCount, 0),
          mentionCount: channels.reduce((sum, channel) => sum + channel.mentionCount, 0),
          mentionsPartial: channels.some((channel) => channel.mentionsPartial),
          lastActivityMs: activity.length ? Math.max(...activity) : null, channels };
      });
      return { accountId: local, spaces };
    },
    scoped_list_spaces() {
      const local = context.localAccountId();
      return {
        spaces: state.spaces
          .filter((space) => findMember(space, local) !== null)
          .map((space) => spaceSummary(space, local)),
        // Plan slice S37f, 0.0.1 test #75: the Spaces still being fetched,
        // only in the `syncing-space` scenario.
        syncing: state.syncing.map((entry) => ({ ...entry })),
        // The preview world never exceeds the directory bound.
        directoryOverflow: 0,
      };
    },
    // 0.0.1 test #75: a retry marks the Space tried now; a removal drops it.
    scoped_retry_syncing_space(args) {
      const entry = state.syncing.find((space) => space.spaceId === args.spaceId);
      if (entry === undefined) refuse("scoped_not_found");
      entry.lastAttemptMs = Date.now();
      context.invalidate(scope.spaceList());
      return null;
    },
    scoped_remove_syncing_space(args) {
      const index = state.syncing.findIndex((space) => space.spaceId === args.spaceId);
      if (index === -1) refuse("scoped_not_found");
      state.syncing.splice(index, 1);
      context.invalidate(scope.spaceList());
      return { outcome: "pending" };
    },
    scoped_create_space(args) {
      assertName(args.name);
      if (!["invite_only", "approval", "open"].includes(args.joinPolicy)) refuse("scoped_invalid_input");
      const space = newSpace(args.name);
      space.joinPolicy = args.joinPolicy;
      // Plan slice T15: the two channels the backend makes right after a
      // new Space, in that order, whatever the language.
      space.channels.push(
        newChannel("general-chat", "text", { kind: "open" }),
        newChannel("general-voice", "voice", { kind: "open" }),
      );
      state.spaces.push(space);
      context.invalidate(scope.spaceList());
      return {
        spaceId: space.spaceId,
        genesisOperationId: context.nextId("genesis"),
        defaultChannelsError: null,
      };
    },
    // `space_template_commands.rs`: build the ordinary Space, roles, categories
    // and channels from a v1 plan. The applier then sets slow modes, forum
    // tags, AutoMod, join guard, icon and welcome through their own commands.
    scoped_create_space_from_template_plan(args) {
      const plan = args?.plan;
      if (typeof plan?.name !== "string" || plan.name.trim().length === 0) refuse("scoped_invalid_input");
      const space = newSpace(plan.name.trim());
      const roleIds = new Map();
      for (const role of plan.roles ?? []) {
        const defined = {
          roleId: context.nextId("role"),
          name: role.name,
          permissions: [...role.permissions],
          color: role.color ?? null,
          badge: null,
          hoist: role.hoist === true,
        };
        space.roles.push(defined);
        roleIds.set(defined.name, defined.roleId);
      }
      const categoryIds = new Map();
      for (const name of plan.categories ?? []) {
        const created = { categoryId: context.nextId("category"), name };
        space.categories.push(created);
        categoryIds.set(name, created.categoryId);
      }
      for (const channel of plan.channels ?? []) {
        const created = newChannel(channel.name, channel.kind, { kind: "open" });
        created.categoryId = channel.category === null || channel.category === undefined
          ? null
          : categoryIds.get(channel.category) ?? null;
        created.topic = channel.topic ?? null;
        created.grants = templateGrants(channel, roleIds);
        space.channels.push(created);
      }
      state.spaces.push(space);
      context.invalidate(scope.spaceList());
      return { spaceId: space.spaceId, missing: [] };
    },
    scoped_space_channels(args) {
      return channelsView(context.memberSpace(args.spaceId));
    },
    scoped_create_channel(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_channels");
      assertName(args.name);
      if (args.channelType !== "text" && args.channelType !== "voice"
        && args.channelType !== "forum" && args.channelType !== "app") {
        refuse("scoped_invalid_input");
      }
      const channel = newChannel(args.name, args.channelType, args.access ?? { kind: "open" });
      channel.icon = args.icon ?? null;
      space.channels.push(channel);
      context.invalidate(scope.space(space.spaceId), scope.spaceList());
      return { channelId: channel.channelId };
    },
    scoped_set_channel_chat(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_channels");
      const channel = context.channel(space, args.channelId);
      if (channel.channelType !== "voice" && channel.channelType !== "app") refuse("scoped_invalid_input");
      if (args.chatChannelId !== null && context.channel(space, args.chatChannelId).channelType !== "text") {
        refuse("scoped_invalid_input");
      }
      channel.chatChannelId = args.chatChannelId ?? undefined;
      context.invalidate(scope.space(space.spaceId), scope.spaceList());
      return { operationId: context.nextId("channel-chat") };
    },
    scoped_update_channel(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_channels");
      const channel = context.channel(space, args.channelId);
      if (args.name !== undefined) {
        assertName(args.name);
        channel.name = args.name;
      }
      if (args.topic !== undefined) {
        channel.topic = args.topic === "" ? null : assertTopic(args.topic);
      }
      // Test round 1, T10: an empty icon clears it, as an empty topic does.
      if (args.icon !== undefined) {
        channel.icon = args.icon === "" ? null : args.icon;
      }
      return operation(
        "channel-update",
        scope.space(space.spaceId),
        scope.channel(space.spaceId, channel.channelId),
      );
    },
    scoped_delete_channel(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_channels");
      const deleted = context.channel(space, args.channelId);
      space.channels = space.channels.filter((channel) => channel !== deleted);
      if (state.voice.channel?.channelId === deleted.channelId) {
        state.voice.channel = null;
        context.emit(VOICE_CHANGED_EVENT, { kind: "state" });
      }
      // The channel no longer exists to name; an open view learns this from
      // the same invalidation and answers "scoped_not_found" on its next
      // read, same as any other unknown channel id.
      return operation(
        "channel-delete",
        scope.space(space.spaceId),
        scope.channel(space.spaceId, deleted.channelId),
      );
    },
    scoped_rename_space(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_space");
      assertName(args.name);
      space.name = args.name;
      return operation("rename-space", scope.spaceList(), scope.space(space.spaceId));
    },
    scoped_delete_space(args) {
      const space = context.memberSpace(args.spaceId);
      context.requireOwner(space);
      space.archived = true;
      // The owner's own deleted Space disappears from their own list; other
      // members keep their membership and see the archived summary.
      space.members = space.members.filter((member) => member.accountId !== space.ownerAccountId);
      if (state.voice.channel?.spaceId === space.spaceId) {
        state.voice.channel = null;
        context.emit(VOICE_CHANGED_EVENT, { kind: "state" });
      }
      return operation("delete-space", scope.spaceList(), scope.space(space.spaceId));
    },
    // Preview only (a scenario's steps, the console): the owner deletes a Space on another
    // device. This device is a member: it keeps its membership and lists the Space as archived
    // until it leaves (the backend then drops its call in that Space), and the app is told with
    // the Space list's invalidation.
    preview_owner_deletes_space(args) {
      const space = context.memberSpace(args.spaceId);
      if (space.ownerAccountId === context.localAccountId()) refuse("scoped_rejected");
      space.archived = true;
      if (state.voice.channel?.spaceId === space.spaceId) {
        state.voice.channel = null;
        context.emit(VOICE_CHANGED_EVENT, { kind: "state" });
      }
      context.invalidate(scope.spaceList(), scope.space(space.spaceId));
      return null;
    },
    // P-PRESENCE-SCALE section 3: members by account, a page at a time.
    scoped_space_members_page(args) {
      const space = context.memberSpace(args.spaceId);
      const local = context.localAccountId();
      if (!Number.isInteger(args.limit) || args.limit < 0) refuse("scoped_invalid_input");
      const limit = Math.min(args.limit, 500);
      const sorted = [...space.members].sort((left, right) => (left.accountId < right.accountId ? -1 : 1));
      const after = sorted.filter((member) => args.after === undefined || member.accountId > args.after);
      const page = after.slice(0, limit);
      return {
        members: page.map((member) => memberView(space, member, local, context.world.photos)),
        next: after.length > page.length && page.length > 0 ? page[page.length - 1].accountId : null,
        total: sorted.length,
        bots: sorted.filter((member) => member.automated === true).length,
      };
    },
    // Which of the reader's Spaces list each asked account, in the order asked (decision, 2026-10-24).
    scoped_shared_spaces(args) {
      const local = context.localAccountId();
      if (!Array.isArray(args.accountIds) || args.accountIds.length > 500) refuse("scoped_invalid_input");
      const mine = state.spaces.filter(
        (space) => space.productKind !== "group" && findMember(space, local) !== null,
      );
      return {
        accounts: args.accountIds.map((accountId) => ({
          accountId,
          spaceIds:
            accountId === local
              ? []
              : mine.filter((space) => findMember(space, accountId) !== null).map((space) => space.spaceId),
        })),
      };
    },
    scoped_space_members_by_id(args) {
      const space = context.memberSpace(args.spaceId);
      const local = context.localAccountId();
      if (!Array.isArray(args.accountIds) || args.accountIds.length > 500) refuse("scoped_invalid_input");
      const wanted = new Set(args.accountIds);
      return {
        members: space.members
          .filter((member) => wanted.has(member.accountId))
          .map((member) => memberView(space, member, local, context.world.photos)),
      };
    },
    scoped_request_member_cards(args) {
      context.memberSpace(args.spaceId);
      if (!Array.isArray(args.accountIds) || args.accountIds.length === 0 || args.accountIds.length > 64) {
        refuse("scoped_invalid_input");
      }
      return null;
    },
    // docs/design/bot-accounts.md: the slash commands a member answers, from the fixture.
    scoped_bot_commands(args) {
      const space = context.memberSpace(args.spaceId);
      const member = findMember(space, args.accountId);
      if (member === null) refuse("scoped_not_found");
      const commands = member.commands ?? [];
      return { status: commands.length > 0 ? "ready" : "none", commands };
    },
    // The photo a member shows in a Space: the world's profile photo, raw; empty for none.
    scoped_member_photo(args) {
      const space = context.memberSpace(args.spaceId);
      if (findMember(space, args.accountId) === null) refuse("scoped_not_found");
      const photo = context.world.photos[args.accountId];
      if (photo === undefined) return new ArrayBuffer(0);
      const binary = atob(photo.base64);
      return Uint8Array.from(binary, (character) => character.charCodeAt(0)).buffer;
    },
    scoped_set_on_screen(args) {
      if (args.spaceId === undefined && args.channelId !== undefined) refuse("scoped_invalid_input");
      state.onScreen = args.spaceId === undefined ? null : { spaceId: args.spaceId, channelId: args.channelId ?? null };
      return null;
    },
    scoped_create_category(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_channels");
      assertName(args.name);
      const created = { categoryId: context.nextId("category"), name: args.name };
      space.categories.push(created);
      context.invalidate(scope.space(space.spaceId));
      return { categoryId: created.categoryId };
    },
    scoped_rename_category(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_channels");
      assertName(args.name);
      category(space, args.categoryId).name = args.name;
      return operation("category", scope.space(space.spaceId));
    },
    scoped_archive_category(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_channels");
      const archived = category(space, args.categoryId);
      space.categories = space.categories.filter((candidate) => candidate !== archived);
      for (const channel of space.channels) {
        if (channel.categoryId === archived.categoryId) channel.categoryId = null;
      }
      return operation("category", scope.space(space.spaceId));
    },
    scoped_move_channel(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_channels");
      const moved = context.channel(space, args.channelId);
      if (args.categoryId !== null) category(space, args.categoryId);
      space.channels = space.channels.filter((channel) => channel !== moved);
      moved.categoryId = args.categoryId;
      const anchorIndex = (channelIdToFind) =>
        space.channels.findIndex((channel) => channel.channelId === channelIdToFind);
      let index = space.channels.length;
      if (args.afterChannelId !== null && anchorIndex(args.afterChannelId) >= 0) {
        index = anchorIndex(args.afterChannelId) + 1;
      } else if (args.beforeChannelId !== null && anchorIndex(args.beforeChannelId) >= 0) {
        index = anchorIndex(args.beforeChannelId);
      }
      space.channels.splice(index, 0, moved);
      return operation("move", scope.space(space.spaceId));
    },
    // The move into a category, and in the same batch the channel follows it (needs `manage_roles`).
    scoped_move_channel_and_sync(args) {
      const space = context.memberSpace(args.spaceId);
      if (args.categoryId === null) refuse("scoped_invalid_input");
      handlers.scoped_move_channel(args);
      const held = permissionsOf(space, context.localAccountId());
      let synced = false;
      if (held.includes("manage_roles")) {
        synced = true;
        const channel = context.channel(space, args.channelId);
        const target = category(space, args.categoryId);
        channel.permissionSource = { categoryId: target.categoryId, name: target.name };
        channel.permissionOverrides = [];
      }
      return { ...operation("move", scope.space(space.spaceId)), synced };
    },
    scoped_set_space_avatar(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_space");
      if (typeof args.avatarBase64 !== "string" || args.avatarBase64.length === 0) {
        refuse("scoped_invalid_input");
      }
      const mediaType = sniffAvatarMediaType(args.avatarBase64);
      const response = operation("avatar", scope.spaceList(), scope.space(space.spaceId));
      space.avatar = {
        operationId: response.operationId,
        mediaType,
        pixelWidth: 256,
        pixelHeight: 256,
        encodedBytes: Math.floor((args.avatarBase64.length * 3) / 4),
        available: true,
      };
      space.avatarImage = {
        mediaType,
        pixelWidth: 256,
        pixelHeight: 256,
        dataBase64: args.avatarBase64,
      };
      return response;
    },
    scoped_clear_space_avatar(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_space");
      space.avatar = null;
      space.avatarImage = null;
      return operation("avatar", scope.spaceList(), scope.space(space.spaceId));
    },
    scoped_space_avatar_image(args) {
      const space = context.memberSpace(args.spaceId);
      if (space.avatar === null) return { image: null };
      if (!space.avatar.available) refuse("scoped_not_found");
      return { image: { ...space.avatarImage } };
    },
    scoped_fetch_space_avatar(args) {
      const space = context.memberSpace(args.spaceId);
      if (space.avatar === null) refuse("scoped_not_found");
      if (!space.avatar.available) {
        if (context.offline) refuse("scoped_network_unavailable");
        space.avatar.available = true;
      }
      return { fetched: true };
    },
    scoped_set_space_banner(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_space");
      return writeCover(space, "banner", args, "banner", scope.spaceList(), scope.space(space.spaceId));
    },
    scoped_clear_space_banner(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_space");
      space.banner = null;
      space.bannerImage = null;
      return operation("banner", scope.spaceList(), scope.space(space.spaceId));
    },
    scoped_space_banner_image(args) {
      return coverImageOf(context.memberSpace(args.spaceId), "banner");
    },
    scoped_fetch_space_banner(args) {
      return fetchCoverOf(context.memberSpace(args.spaceId), "banner");
    },
    scoped_set_channel_cover(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_channels");
      const channel = context.channel(space, args.channelId);
      return writeCover(channel, "cover", args, "channel-cover", scope.space(space.spaceId),
        scope.channel(space.spaceId, channel.channelId));
    },
    scoped_clear_channel_cover(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_channels");
      const channel = context.channel(space, args.channelId);
      channel.cover = null;
      channel.coverImage = null;
      return operation("channel-cover", scope.space(space.spaceId), scope.channel(space.spaceId, channel.channelId));
    },
    scoped_channel_cover_image(args) {
      const space = context.memberSpace(args.spaceId);
      return coverImageOf(context.channel(space, args.channelId), "cover");
    },
    scoped_fetch_channel_cover(args) {
      const space = context.memberSpace(args.spaceId);
      return fetchCoverOf(context.channel(space, args.channelId), "cover");
    },
    scoped_create_invite_link(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "invite");
      if (findMember(space, args.targetAccountId) !== null) refuse("scoped_rejected");
      refuseFullSpace(space);
      const invite = previewInvite(context, args.targetAccountId);
      space.invites.push(invite);
      context.invalidate(scope.space(space.spaceId));
      return {
        linkText: `${INVITE_LINK_PREFIX}${base64UrlFromHex(space.spaceId)}`,
        inviteOperationId: invite.inviteOperationId,
      };
    },
    scoped_cancel_invite(args) {
      const space = context.memberSpace(args.spaceId);
      const invite = space.invites.find(
        (candidate) => candidate.inviteOperationId === args.inviteOperationId,
      );
      if (invite === undefined) refuse("scoped_not_found");
      if (invite.cancelled || findMember(space, invite.targetAccountId) !== null) {
        refuse("scoped_rejected");
      }
      invite.cancelled = true;
      context.invalidate(scope.space(space.spaceId));
      return { cancellationOperationId: context.nextId("cancel-invite") };
    },
    // Labelled in-memory preview: the invites this preview made, one page, no signed history.
    // An invite whose person is in the Space reads as used, which only an acceptance proves.
    scoped_targeted_invites(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "invite");
      if (args.cursor !== null) refuse("scoped_invalid_input");
      const now = Date.now();
      const lifecycle = (invite) => {
        if (findMember(space, invite.targetAccountId) !== null) return "used";
        if (invite.cancelled) return "revoked";
        return now >= invite.expiresAtMs ? "expired" : "available";
      };
      return {
        accountId: context.localAccountId(),
        localDeviceId: context.localDeviceId(),
        localDeviceGeneration: context.world.snapshot.account.deviceGeneration,
        spaceId: space.spaceId,
        capturedAtMs: now,
        rows: space.invites.slice(-100).map((invite) => {
          const state = lifecycle(invite);
          return {
            inviteOperationId: invite.inviteOperationId,
            targetAccountId: invite.targetAccountId,
            issuedAtMs: invite.issuedAtMs,
            expiresAtMs: invite.expiresAtMs,
            lifecycle: state,
            acceptedOperationId: state === "used" ? `${invite.inviteOperationId.slice(0, 62)}ac` : null,
          };
        }),
        partial: false,
        nextCursor: null,
      };
    },
    scoped_redeem_invite_link(args) {
      refuseRacingFullLink(args.linkText);
      if (linkSpaceId(args.linkText, INVITE_LINK_PREFIX) === null) {
        refuse("scoped_invalid_input");
      }
      if (context.offline) refuse("scoped_network_unavailable");
      // Every preview invite lands in the one Space the fixtures keep for it.
      const joined = buildSpaceState(state.joinableSpace, context.world.localKey);
      if (state.spaces.some((space) => space.spaceId === joined.spaceId)) {
        refuse("scoped_rejected");
      }
      const local = context.localAccountId();
      if (findMember(joined, local) === null) {
        refuseFullSpace(joined);
        // An account created in the preview itself is not the fixtures' own.
        joined.members.push({
          accountId: local,
          membershipOperationId: context.nextId("membership"),
          isAdmin: false,
          roleIds: [],
        });
      }
      state.spaces.push(joined);
      context.invalidate(scope.spaceList());
      return { spaceId: joined.spaceId };
    },
    scoped_join_policy(args) {
      return { policy: context.memberSpace(args.spaceId).joinPolicy };
    },
    scoped_set_join_policy(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "manage_space");
      if (!["invite_only", "approval", "open"].includes(args.policy)) {
        refuse("scoped_invalid_input");
      }
      space.joinPolicy = args.policy;
      return operation("join-policy", scope.space(space.spaceId));
    },
    // 6e E1: a Space's join links, each with its own expiry, use limit and
    // approval switch. Every preview link reads as the same text: the
    // preview's redemption only needs the Space it names.
    scoped_create_join_link(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "invite");
      refuseFullSpace(space);
      if (space.joinPolicy === "invite_only" && space.productKind !== "group") refuse("scoped_rejected");
      const lifetime = args.expiresInMs ?? null;
      const uses = args.maxUses ?? null;
      if ((lifetime !== null && lifetime < 60_000) || (uses !== null && (uses < 1 || uses > (space.productKind === "group" ? 65535 : 100)))) {
        refuse("scoped_invalid_input");
      }
      space.joinLinks ??= [];
      if (space.joinLinks.length >= 64) refuse("scoped_rejected");
      const now = Date.now();
      const link = {
        linkOperationId: context.nextId("join-link"),
        creatorAccountId: context.localAccountId(),
        createdAtMs: now,
        expiresAtMs: lifetime === null ? null : now + lifetime,
        maxUses: uses,
        uses: 0,
        requiresApproval: args.requiresApproval === true,
        admits: true,
        own: true,
      };
      space.joinLinks.unshift(link);
      context.invalidate(scope.space(space.spaceId));
      return {
        linkText: `${JOIN_LINK_PREFIX}${base64UrlFromHex(space.spaceId)}`,
        linkOperationId: link.linkOperationId,
      };
    },
    scoped_join_link_text(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "invite");
      const link = (space.joinLinks ?? []).find(
        (candidate) => candidate.linkOperationId === args.linkOperationId && candidate.own,
      );
      if (link === undefined) refuse("scoped_not_found");
      return {
        linkText: `${JOIN_LINK_PREFIX}${base64UrlFromHex(space.spaceId)}`,
        linkOperationId: link.linkOperationId,
      };
    },
    scoped_join_links(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "invite");
      const now = Date.now();
      return {
        links: (space.joinLinks ?? []).map((link) => ({
          ...link,
          admits:
            (link.expiresAtMs === null || link.expiresAtMs > now) &&
            (link.maxUses === null || link.uses < link.maxUses),
        })),
      };
    },
    // 6e E2 and E3: the preview's links are calm unless a fixture says otherwise.
    scoped_join_guard(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "invite");
      return {
        workBits: 8,
        surgeUntilMs: space.joinSurgeUntilMs ?? null,
        recentJoins: space.joinSurgeUntilMs === undefined ? 0 : 14,
      };
    },
    scoped_revoke_join_link(args) {
      const space = context.memberSpace(args.spaceId);
      const links = space.joinLinks ?? [];
      const link = links.find((candidate) => candidate.linkOperationId === args.linkOperationId);
      if (link === undefined) refuse("scoped_not_found");
      if (link.creatorAccountId !== context.localAccountId()) {
        context.requirePermission(space, "invite");
      }
      space.joinLinks = links.filter((candidate) => candidate !== link);
      return operation("join-link-revoke", scope.space(space.spaceId));
    },
    scoped_redeem_join_link(args) {
      if (typeof args.linkText === "string" && args.linkText.toUpperCase().includes("PENDINGFULL")) {
        state.pendingFullLinks ??= new Set();
        if (!state.pendingFullLinks.has(args.linkText)) {
          state.pendingFullLinks.add(args.linkText);
          return { outcome: "requestPending", spaceId: state.spaces[0].spaceId };
        }
        state.refusedFullLinks ??= new Set();
        state.refusedFullLinks.add(args.linkText);
        refuse("scoped_space_full");
      }
      refuseRacingFullLink(args.linkText);
      const linked = linkSpaceId(args.linkText, JOIN_LINK_PREFIX);
      if (linked === null) refuse("scoped_invalid_input");
      if (context.offline) refuse("scoped_network_unavailable");
      const known = state.spaces.find((space) => space.spaceId === linked);
      if (known !== undefined && findMember(known, context.localAccountId()) !== null) {
        return { outcome: "joined", spaceId: linked };
      }
      if (known !== undefined) refuseFullSpace(known);
      // #35: the request waits in the Spaces list until it is answered.
      state.pendingJoins ??= [];
      if (!state.pendingJoins.some((join) => join.spaceId === linked)) {
        state.pendingJoins.push({ spaceId: linked, spaceName: known?.name ?? "Kyoto Night Market", requestedAtMs: Date.now(), status: "waiting", waitingForMember: false });
      }
      context.invalidate(scope.spaceList());
      return { outcome: "requestPending", spaceId: linked };
    },
    // #35: this device's own waiting (or declined) requests.
    scoped_pending_joins() {
      return { joins: (state.pendingJoins ?? []).map((join) => ({ ...join })) };
    },
    scoped_cancel_pending_join(args) {
      const before = (state.pendingJoins ?? []).length;
      state.pendingJoins = (state.pendingJoins ?? []).filter((join) => join.spaceId !== args.spaceId);
      const removed = state.pendingJoins.length !== before;
      if (removed) context.invalidate(scope.spaceList());
      return removed;
    },
    // #36: the requests waiting in each Space this device may approve in.
    scoped_join_request_counts() {
      const local = context.localAccountId();
      return {
        counts: state.spaces
          .filter((space) => findMember(space, local) !== null && permissionsOf(space, local).includes("invite") && space.joinRequests.length > 0)
          .map((space) => ({ spaceId: space.spaceId, count: space.joinRequests.length })),
      };
    },
    // Preview only (walks, the console): seeds a request this device sent, answers one, or adds requests to a Space.
    preview_seed_pending_join(args) {
      state.pendingJoins ??= [];
      state.pendingJoins.push({ spaceId: args.spaceId, spaceName: args.spaceName ?? null, requestedAtMs: Date.now() - 3_600_000,
        status: args.status ?? "waiting", waitingForMember: args.waitingForMember === true });
      context.invalidate(scope.spaceList());
      return null;
    },
    preview_answer_pending_join(args) {
      const join = (state.pendingJoins ?? []).find((candidate) => candidate.spaceId === args.spaceId);
      if (join === undefined) refuse("scoped_not_found");
      if (args.outcome === "declined") join.status = "declined";
      else state.pendingJoins = state.pendingJoins.filter((candidate) => candidate !== join);
      context.invalidate(scope.spaceList());
      return null;
    },
    preview_add_join_requests(args) {
      const space = context.memberSpace(args.spaceId);
      for (let index = 0; index < (args.count ?? 1); index += 1) {
        const n = space.joinRequests.length;
        space.joinRequests.push({ requesterAccountId: hexId(`preview-requester:${space.spaceId}:${n}`), linkOperationId: null,
          displayName: `Visitor ${n + 1}`, note: n % 2 === 0 ? "Hi! A friend sent me the link." : null, requestedAtMs: Date.now() - n * 60_000 });
      }
      context.invalidate(scope.space(space.spaceId));
      return null;
    },
    // #52: members whose name matches, a page at a time; an empty query matches no one.
    scoped_search_space_members(args) {
      const space = context.memberSpace(args.spaceId);
      const local = context.localAccountId();
      const limit = Math.min(Number(args.limit) || 0, 50);
      const query = String(args.query ?? "").trim().toLocaleLowerCase();
      if (query === "") return { members: [], next: null };
      const contacts = context.world.snapshot?.account?.contacts ?? [];
      const nameOf = (member) => member.searchName
        ?? contacts.find((contact) => contact.accountId === member.accountId)?.profile?.displayName
        ?? (member.accountId === local ? context.world.snapshot?.account?.profile?.displayName : null)
        ?? null;
      const sorted = [...space.members].sort((left, right) => (left.accountId < right.accountId ? -1 : 1))
        .filter((member) => (nameOf(member) ?? "").toLocaleLowerCase().includes(query));
      const after = sorted.filter((member) => args.after == null || member.accountId > args.after);
      const page = after.slice(0, limit);
      return {
        members: page.map((member) => ({ ...memberView(space, member, local, context.world.photos), displayName: nameOf(member) })),
        next: after.length > page.length && page.length > 0 ? page[page.length - 1].accountId : null,
      };
    },
    // Preview only: pads a Space with `count` members named "Member 0001"… (the #52 scale check).
    // `named: false` adds members with no name, for a member-list change that leaves every
    // mention name as it was (F1's row-render check).
    preview_pad_members(args) {
      const space = context.memberSpace(args.spaceId);
      const start = space.members.length;
      for (let index = 0; index < (args.count ?? 5000); index += 1) {
        const label = `pad:${space.spaceId}:${start + index}`;
        space.members.push({ accountId: hexId(label), membershipOperationId: hexId(`membership:${label}`), isAdmin: false, roleIds: [],
          ...(args.named === false ? {} : { searchName: `Member ${String(start + index).padStart(4, "0")}` }) });
      }
      context.invalidate(scope.space(space.spaceId));
      return null;
    },
    scoped_pending_join_requests(args) {
      const space = context.memberSpace(args.spaceId);
      // A capture may seed the refusals a full list caused (`?joinRefused=&joinRefusedAt=`).
      const search = typeof window === "undefined"
        ? new URLSearchParams() : new URLSearchParams(window.location.search);
      const refused = Number.parseInt(search.get("joinRefused") ?? "", 10);
      const lastRefused = Number.parseInt(search.get("joinRefusedAt") ?? "", 10);
      return {
        requests: space.joinRequests.map((request) => ({ ...request })),
        refusedCount: Number.isSafeInteger(refused) && refused > 0 ? refused : 0,
        lastRefusedAtMs: Number.isSafeInteger(lastRefused) && lastRefused > 0 ? lastRefused : null,
      };
    },
    scoped_approve_join_request(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "invite");
      refuseFullSpace(space);
      const before = space.joinRequests.length;
      space.joinRequests = space.joinRequests.filter(
        (request) => request.requesterAccountId !== args.requesterAccountId,
      );
      if (space.joinRequests.length === before) refuse("scoped_not_found");
      context.invalidate(scope.space(space.spaceId));
      return { inviteOperationId: context.nextId("invite") };
    },
    scoped_deny_join_request(args) {
      const space = context.memberSpace(args.spaceId);
      context.requirePermission(space, "invite");
      const before = space.joinRequests.length;
      space.joinRequests = space.joinRequests.filter(
        (request) => request.requesterAccountId !== args.requesterAccountId,
      );
      const removed = space.joinRequests.length !== before;
      if (removed) context.invalidate(scope.space(space.spaceId));
      return { removed };
    },
  };
  return handlers;
}
