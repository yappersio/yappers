import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildPreviewWorld,
  createDirectMessageBackend,
  createPairingBackend,
  createScopedBackend,
  previewIds,
  resolveCatalogueScenario,
  resolvePreviewScenario,
  type PreviewHost,
  type PreviewScenarioName,
} from "../../e2e/preview/index.mjs";
import {
  cancelDevicePairing,
  commandErrorCode,
  discardSpaceAttachmentSelection,
  pickSpaceAttachments,
  removeSpaceAttachmentSelectionFile,
  resumeDevicePairing,
  startDevicePairing,
  type AppSnapshot,
  type ConversationPageResponse,
  type JoinerPairingSnapshot,
} from "../bridge/backend";
import { getMailboxSettings, setMailboxSettings } from "../bridge/mailboxSettingsBridge";
import {
  scopedExportAttachment,
  scopedFetchAttachment,
  scopedSendAttachments,
} from "../bridge/scopedAttachmentsBridge";
import {
  scopedClearSpaceAvatar,
  scopedFetchSpaceAvatar,
  scopedSetSpaceAvatar,
  scopedSpaceAvatarImage,
} from "../bridge/scopedAvatarBridge";
import {
  scopedArchiveCategory,
  scopedCreateCategory,
  scopedMoveChannel,
  scopedRenameCategory,
  scopedSearchMessages,
} from "../bridge/scopedCategoriesBridge";
import {
  scopedChannelAccess,
  scopedGrantChannelAccess,
  scopedRevokeChannelAccess,
} from "../bridge/scopedChannelAccessBridge";
import { scopedHistoryPolicy, scopedSetHistoryPolicy } from "../bridge/scopedHistoryBridge";
import {
  scopedCancelInvite,
  scopedCreateInviteLink,
  scopedRedeemInviteLink,
} from "../bridge/scopedInvitesBridge";
import {
  scopedApproveJoinRequest,
  scopedCreateJoinLink,
  scopedDenyJoinRequest,
  scopedJoinPolicy,
  scopedPendingJoinRequests,
  scopedRedeemJoinLink,
  scopedSetJoinPolicy,
} from "../bridge/scopedJoinBridge";
import {
  scopedChannelMessages,
  scopedDeleteMessage,
  scopedEditMessage,
  scopedMarkChannelRead,
  scopedSendMessage,
  type ScopedMessagePageResponse,
} from "../bridge/scopedMessagesBridge";
import type { ScopedMessage } from "../bridge/scopedMessageDto";
import {
  scopedBanMember,
  scopedKickMember,
  scopedLeaveSpace,
  scopedSpaceModeration,
  scopedUnbanMember,
} from "../bridge/scopedModerationBridge";
import {
  scopedAppointAdmin,
  scopedAssignRole,
  scopedDefineRole,
  scopedDeleteRole,
  scopedRemoveAdmin,
  scopedSpaceRoles,
  scopedUnassignRole,
  scopedUpdateRole,
} from "../bridge/scopedRolesBridge";
import {
  scopedCreateChannel,
  scopedCreateSpace,
  scopedListSpaces,
  scopedSpaceChannels,
  scopedSpaceMembers,
} from "../bridge/scopedSpacesBridge";
import {
  listenForScopedVoiceChanges,
  listenForScopedVoiceSpeaking,
  scopedVoiceDevices,
  scopedVoiceJoin,
  scopedVoiceLeave,
  scopedVoiceParticipants,
  scopedVoiceSelectDevices,
  scopedVoiceSetFlags,
  scopedVoiceSetPushToTalk,
  scopedVoiceSetTransmit,
  scopedVoiceSpeakers,
  scopedVoiceState,
  SCOPED_VOICE_CHANGED_EVENT,
  SCOPED_VOICE_SPEAKING_EVENT,
  type ScopedVoiceSpeakers,
} from "../bridge/scopedVoiceBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const TOKYO = previewIds.space("tokyo");
const TOKYO_GENERAL = previewIds.channel("tokyo", "general");
const TOKYO_LOUNGE = previewIds.channel("tokyo", "lounge");
const ISTANBUL = previewIds.space("istanbul");
const LOCAL = previewIds.localAccountId;

interface Emitted {
  event: string;
  payload: unknown;
}

/** Puts the scenario's scoped backend behind the mocked `invoke`; `runScheduled` lands its later effects. */
function installScenario(scenario: PreviewScenarioName, options?: { crowd?: boolean }) {
  const emitted: Emitted[] = [];
  const scheduled: (() => void)[] = [];
  const host: PreviewHost = {
    emit: (event, payload) => {
      emitted.push({ event, payload });
    },
    revision: () => 12,
    accountId: () => LOCAL,
    deviceId: () => previewIds.localDeviceId,
    schedule: (callback) => {
      scheduled.push(callback);
    },
  };
  const backend = createScopedBackend(buildPreviewWorld(scenario, options), host);
  const pairing = createPairingBackend();
  vi.mocked(invoke).mockImplementation((command, args) =>
    pairing.handles(command) ? pairing.invoke(command, args) : backend.invoke(command, args),
  );
  return {
    backend,
    pairing,
    emitted,
    runScheduled() {
      for (const callback of scheduled.splice(0)) callback();
    },
  };
}

async function allMessages(spaceId: string, channelId: string): Promise<ScopedMessage[]> {
  const messages: ScopedMessage[] = [];
  let before: string | null = null;
  do {
    const page: ScopedMessagePageResponse = await scopedChannelMessages(
      spaceId,
      channelId,
      before,
      20,
    );
    messages.push(...page.messages);
    before = page.nextCursor;
  } while (before !== null);
  return messages;
}

function registeredHandler(name: string): (event: { payload: unknown }) => void {
  const call = vi.mocked(listen).mock.calls.find(([event]) => event === name);
  if (call === undefined) throw new Error(`no listener for ${name}`);
  return call[1] as unknown as (event: { payload: unknown }) => void;
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(listen).mockReset();
  vi.mocked(listen).mockResolvedValue(vi.fn());
});

describe("preview scoped backend reads", () => {
  it("answers every read of every Space in a shape its bridge parses", async () => {
    installScenario("default");
    const { spaces } = await scopedListSpaces();
    expect(spaces.map((space) => space.name)).toEqual([
      "Tokyo Crew",
      "Istanbul",
      "Hub Dev",
      "Night Owls",
      "Film Club",
    ]);
    for (const space of spaces) {
      const { channels } = await scopedSpaceChannels(space.spaceId);
      await scopedSpaceMembers(space.spaceId);
      await scopedSpaceRoles(space.spaceId);
      await scopedSpaceModeration(space.spaceId);
      await scopedHistoryPolicy(space.spaceId);
      await scopedJoinPolicy(space.spaceId);
      await scopedPendingJoinRequests(space.spaceId);
      if (space.avatar !== null) {
        if (!space.avatar.available) await scopedFetchSpaceAvatar(space.spaceId);
        expect((await scopedSpaceAvatarImage(space.spaceId)).image).not.toBeNull();
      }
      for (const channel of channels) {
        if (space.permissions.includes("manage_channels")) {
          await scopedChannelAccess(space.spaceId, channel.channelId);
        }
        if (channel.channelType === "voice") {
          await scopedVoiceParticipants(space.spaceId, channel.channelId);
        } else {
          await allMessages(space.spaceId, channel.channelId);
        }
      }
    }
    await scopedVoiceState();
    await scopedVoiceDevices();
    await scopedVoiceSpeakers();
    await getMailboxSettings();
  });

  it("fills the busiest channel with a long, varied history", async () => {
    installScenario("default");
    const messages = await allMessages(TOKYO, TOKYO_GENERAL);
    expect(messages.length).toBeGreaterThanOrEqual(40);
    expect(new Set(messages.map((message) => message.messageId)).size).toBe(messages.length);
    expect(messages.map((message) => message.createdAtMs)).toEqual(
      [...messages.map((message) => message.createdAtMs)].sort((left, right) => right - left),
    );
    expect(new Set(messages.map((message) => message.authorAccountId)).size).toBe(6);
    expect(messages.some((message) => message.edited)).toBe(true);
    expect(messages.some((message) => message.content.kind === "deleted")).toBe(true);
    const mediaTypes = messages.flatMap((message) =>
      message.content.kind === "available"
        ? message.content.attachments.map((attachment) => attachment.mediaType)
        : [],
    );
    expect(mediaTypes).toContain("image/jpeg");
    expect(mediaTypes).toContain("application/pdf");
    const ownTicks = new Set(
      messages
        .filter((message) => message.authorAccountId === LOCAL)
        .map((message) => message.delivery),
    );
    expect(ownTicks).toEqual(new Set(["sent", "delivered"]));
    expect(
      messages
        .filter((message) => message.authorAccountId !== LOCAL)
        .every((message) => message.delivery === null),
    ).toBe(true);
  });

  it("lists a private channel only to who reads it and marks read-only channels", async () => {
    installScenario("default");
    const tokyo = await scopedSpaceChannels(TOKYO);
    const mods = tokyo.channels.find((channel) => channel.name === "mods");
    expect(mods?.isPrivate).toBe(true);
    const hubDev = await scopedSpaceChannels(previewIds.space("hub-dev"));
    expect(hubDev.channels.map((channel) => channel.name)).not.toContain("maintainers");
    expect(hubDev.channels.find((channel) => channel.name === "releases")?.mode).toBe(
      "read_only",
    );
    expect(tokyo.channels.some((channel) => channel.unreadCount > 0)).toBe(true);
  });
});

describe("preview scoped backend messages", () => {
  it("sends a message that reads back newest first as sent, then delivered", async () => {
    const { emitted, runScheduled } = installScenario("default");
    const sent = await scopedSendMessage(TOKYO, TOKYO_GENERAL, "Leaving now!");
    const [newest] = (await scopedChannelMessages(TOKYO, TOKYO_GENERAL, null, 5)).messages;
    expect(newest?.messageId).toBe(sent.messageId);
    expect(newest?.content).toEqual({ kind: "available", text: "Leaving now!", attachments: [] });
    expect(newest?.delivery).toBe("sent");
    expect(emitted).toContainEqual({
      event: "app-state-changed",
      payload: {
        revision: 12,
        accountId: LOCAL,
        sessionId: 1,
        full: false,
        scopes: [{ kind: "spaceChannel", spaceId: TOKYO, channelId: TOKYO_GENERAL }],
      },
    });
    runScheduled();
    const [delivered] = (await scopedChannelMessages(TOKYO, TOKYO_GENERAL, null, 1)).messages;
    expect(delivered?.delivery).toBe("delivered");
  });

  it("edits and deletes the local account's own message and refuses another's edit", async () => {
    installScenario("default");
    const sent = await scopedSendMessage(TOKYO, TOKYO_GENERAL, "tpyo");
    await scopedEditMessage(TOKYO, TOKYO_GENERAL, sent.operationId, "typo");
    let [newest] = (await scopedChannelMessages(TOKYO, TOKYO_GENERAL, null, 1)).messages;
    expect(newest?.edited).toBe(true);
    expect(newest?.content).toEqual({ kind: "available", text: "typo", attachments: [] });
    await scopedDeleteMessage(TOKYO, TOKYO_GENERAL, sent.operationId);
    [newest] = (await scopedChannelMessages(TOKYO, TOKYO_GENERAL, null, 1)).messages;
    expect(newest?.content).toEqual({ kind: "deleted" });
    const history = await allMessages(TOKYO, TOKYO_GENERAL);
    const someoneElses = history.find((message) => message.authorAccountId !== LOCAL);
    if (someoneElses === undefined) throw new Error("no message by another account");
    await expect(
      scopedEditMessage(TOKYO, TOKYO_GENERAL, someoneElses.createOperationId, "hijack"),
    ).rejects.toEqual({ code: "scoped_rejected" });
  });

  it("marks a channel read and searches it folding case and accents", async () => {
    installScenario("default");
    await scopedMarkChannelRead(TOKYO, TOKYO_GENERAL, "0".repeat(64));
    const { channels } = await scopedSpaceChannels(TOKYO);
    expect(channels.find((channel) => channel.channelId === TOKYO_GENERAL)?.unreadCount).toBe(0);
    const found = await scopedSearchMessages(TOKYO, TOKYO_GENERAL, "GUNAYDIN", null, 10);
    expect(found.results).toHaveLength(1);
    const coffee = await scopedSearchMessages(TOKYO, TOKYO_GENERAL, "coffee", null, 1);
    expect(coffee.nextCursor).not.toBeNull();
  });

  it("picks, trims, sends, fetches and exports attachments", async () => {
    installScenario("default");
    const picked = await pickSpaceAttachments(TOKYO, TOKYO_GENERAL);
    expect(picked?.files).toHaveLength(2);
    if (picked === null) return;
    const trimmed = await removeSpaceAttachmentSelectionFile(TOKYO, TOKYO_GENERAL, picked, 0);
    expect(trimmed.selection?.files).toHaveLength(1);
    if (trimmed.selection === null) return;
    const sent = await scopedSendAttachments(TOKYO, TOKYO_GENERAL, null, {
      selectionToken: trimmed.selection.selectionToken,
      generation: trimmed.selection.generation,
    });
    const [newest] = (await scopedChannelMessages(TOKYO, TOKYO_GENERAL, null, 1)).messages;
    expect(newest?.messageId).toBe(sent.messageId);
    const again = await pickSpaceAttachments(TOKYO, TOKYO_GENERAL);
    if (again === null) return;
    await expect(
      discardSpaceAttachmentSelection(TOKYO, TOKYO_GENERAL, again.selectionToken),
    ).resolves.toEqual({ discarded: true });

    const withItinerary = (await allMessages(TOKYO, TOKYO_GENERAL)).find(
      (message) =>
        message.content.kind === "available" &&
        message.content.attachments.some((attachment) => attachment.state === "not_downloaded"),
    );
    if (withItinerary === undefined || withItinerary.content.kind !== "available") {
      throw new Error("no attachment to fetch");
    }
    const attachment = withItinerary.content.attachments[0];
    if (attachment === undefined) throw new Error("no attachment to fetch");
    const fetched = await scopedFetchAttachment(
      TOKYO,
      TOKYO_GENERAL,
      withItinerary.createOperationId,
      attachment.originOperationId,
    );
    expect(fetched.fetched).toBe(true);
    expect(fetched.contentId).not.toBeNull();
    const exported = await scopedExportAttachment(
      TOKYO,
      TOKYO_GENERAL,
      withItinerary.createOperationId,
      attachment.originOperationId,
    );
    expect(exported?.fileBytes).toBe(attachment.plaintextBytes);
  });
});

describe("preview scoped backend writes", () => {
  it("creates Spaces, channels and categories and moves channels between them", async () => {
    installScenario("default");
    const created = await scopedCreateSpace("Board Games");
    expect((await scopedListSpaces()).spaces.map((space) => space.spaceId)).toContain(
      created.spaceId,
    );
    const roleId = previewIds.role("tokyo", "organizer");
    const members = (await scopedSpaceMembers(TOKYO)).members;
    const kenji = members.find((member) => member.accountId === previewIds.account("kenji"));
    if (kenji === undefined) throw new Error("kenji is not a member");
    await scopedCreateChannel(TOKYO, "photo-dump", { kind: "open" }, "text");
    const privateChannel = await scopedCreateChannel(
      TOKYO,
      "planning",
      { kind: "private", grantees: [{ kind: "role", roleId }] },
      "text",
    );
    await scopedCreateChannel(
      TOKYO,
      "news",
      {
        kind: "announcement",
        writers: [
          {
            kind: "member",
            accountId: kenji.accountId,
            membershipOperationId: kenji.membershipOperationId,
          },
        ],
      },
      "text",
    );
    await scopedCreateChannel(TOKYO, "Rooftop", { kind: "open" }, "voice");
    const { categoryId } = await scopedCreateCategory(TOKYO, "Trips");
    await scopedRenameCategory(TOKYO, categoryId, "Travel");
    await scopedMoveChannel(TOKYO, privateChannel.channelId, categoryId, null, null);
    let listed = await scopedSpaceChannels(TOKYO);
    expect(listed.categories).toContainEqual({ categoryId, name: "Travel" });
    const moved = listed.channels.find(
      (channel) => channel.channelId === privateChannel.channelId,
    );
    expect(moved).toMatchObject({ categoryId, isPrivate: true });
    await scopedArchiveCategory(TOKYO, categoryId);
    listed = await scopedSpaceChannels(TOKYO);
    expect(
      listed.channels.find((channel) => channel.channelId === privateChannel.channelId)
        ?.categoryId,
    ).toBeNull();
  });

  it("defines, assigns and deletes roles and appoints Admins only as the owner", async () => {
    installScenario("default");
    const noah = previewIds.account("noah");
    const { roleId } = await scopedDefineRole(TOKYO, "Moderator", ["view_channel", "kick"]);
    await scopedUpdateRole(TOKYO, roleId, "Mods", ["kick", "view_channel", "ban"]);
    await scopedAssignRole(TOKYO, roleId, noah);
    let roles = (await scopedSpaceRoles(TOKYO)).roles;
    expect(roles.find((role) => role.roleId === roleId)).toMatchObject({
      name: "Mods",
      permissions: ["ban", "kick", "view_channel"],
      memberCount: 1,
    });
    await scopedUnassignRole(TOKYO, roleId, noah);
    await scopedDeleteRole(TOKYO, roleId);
    roles = (await scopedSpaceRoles(TOKYO)).roles;
    expect(roles.map((role) => role.roleId)).not.toContain(roleId);
    await expect(scopedAppointAdmin(TOKYO, noah)).rejects.toEqual({ code: "scoped_rejected" });
    const mert = previewIds.account("mert");
    await scopedAppointAdmin(ISTANBUL, mert);
    expect(
      (await scopedSpaceMembers(ISTANBUL)).members.find((member) => member.accountId === mert)
        ?.isAdmin,
    ).toBe(true);
    await scopedRemoveAdmin(ISTANBUL, mert);
  });

  it("grants and revokes channel access, and moderates members", async () => {
    installScenario("default");
    const noah = (await scopedSpaceMembers(TOKYO)).members.find(
      (member) => member.accountId === previewIds.account("noah"),
    );
    if (noah === undefined) throw new Error("noah is not a member");
    const grant = await scopedGrantChannelAccess(
      TOKYO,
      TOKYO_GENERAL,
      {
        kind: "member",
        accountId: noah.accountId,
        membershipOperationId: noah.membershipOperationId,
      },
      "read_only",
      null,
    );
    const { grants } = await scopedChannelAccess(TOKYO, TOKYO_GENERAL);
    expect(grants.map((entry) => entry.grantId)).toContain(grant.operationId);
    await scopedRevokeChannelAccess(TOKYO, TOKYO_GENERAL, grant.operationId);

    await scopedBanMember(TOKYO, noah.accountId);
    let moderation = await scopedSpaceModeration(TOKYO);
    expect(moderation.bans.map((ban) => ban.accountId)).toContain(noah.accountId);
    await scopedUnbanMember(TOKYO, noah.accountId);
    await scopedKickMember(TOKYO, previewIds.account("mert"));
    const members = (await scopedSpaceMembers(TOKYO)).members.map((member) => member.accountId);
    expect(members).not.toContain(noah.accountId);
    expect(members).not.toContain(previewIds.account("mert"));
    moderation = await scopedSpaceModeration(ISTANBUL);
    expect(moderation.canLeave).toBe(false);
    await scopedLeaveSpace(previewIds.space("hub-dev"));
    expect((await scopedListSpaces()).spaces.map((space) => space.name)).not.toContain("Hub Dev");
  });

  it("runs invites, join links, join requests, policies and the avatar", async () => {
    installScenario("default");
    const invite = await scopedCreateInviteLink(TOKYO, previewIds.account("sam"));
    await scopedCancelInvite(TOKYO, invite.inviteOperationId);
    const joined = await scopedRedeemInviteLink(invite.linkText);
    expect((await scopedListSpaces()).spaces.map((space) => space.spaceId)).toContain(
      joined.spaceId,
    );
    await scopedSetJoinPolicy(ISTANBUL, "approval");
    const { linkText } = await scopedCreateJoinLink(ISTANBUL);
    await expect(scopedRedeemJoinLink(linkText, "Deniz")).resolves.toEqual({
      outcome: "joined",
      spaceId: ISTANBUL,
    });
    await scopedApproveJoinRequest(TOKYO, previewIds.account("hana"));
    await expect(scopedDenyJoinRequest(TOKYO, previewIds.account("riku"))).resolves.toEqual({
      removed: true,
    });
    expect((await scopedPendingJoinRequests(TOKYO)).requests).toEqual([]);
    await scopedSetHistoryPolicy(TOKYO, "from_grant");
    expect(await scopedHistoryPolicy(TOKYO)).toEqual({ policy: "from_grant" });

    await scopedSetSpaceAvatar(ISTANBUL, "iVBORw0KGgoAAAANSUhEUg");
    expect((await scopedSpaceAvatarImage(ISTANBUL)).image?.mediaType).toBe("image/png");
    await scopedClearSpaceAvatar(ISTANBUL);
    expect(await scopedSpaceAvatarImage(ISTANBUL)).toEqual({ image: null });
  });

  it("switches the mailbox choice", async () => {
    installScenario("default");
    const route = {
      endpoint_id: "c".repeat(64),
      direct_addresses: ["203.0.113.7:4433"],
      relay_urls: [],
    };
    const custom = await setMailboxSettings({ choice: "custom", route });
    expect(custom).toMatchObject({ choice: "custom", customRoute: route, effective: "custom" });
    const operator = await setMailboxSettings({ choice: "operator" });
    expect(operator).toMatchObject({ choice: "operator", effective: "operator" });
  });
});

describe("preview scoped backend voice", () => {
  it("joins, links up, speaks, mutes and leaves", async () => {
    const { backend, emitted, runScheduled } = installScenario("default");
    const onSpeaking = vi.fn();
    const onChanged = vi.fn();
    await listenForScopedVoiceSpeaking(onSpeaking);
    await listenForScopedVoiceChanges(onChanged);

    const joined = await scopedVoiceJoin(TOKYO, TOKYO_LOUNGE);
    expect(joined).toMatchObject({
      channel: { spaceId: TOKYO, channelId: TOKYO_LOUNGE, muted: false, deafened: false },
      mediaActive: true,
    });
    let { participants } = await scopedVoiceParticipants(TOKYO, TOKYO_LOUNGE);
    expect(participants).toHaveLength(5);
    expect(
      participants
        .filter((participant) => !participant.isLocal)
        .every((participant) => participant.link?.state === "dialing"),
    ).toBe(true);
    runScheduled();
    ({ participants } = await scopedVoiceParticipants(TOKYO, TOKYO_LOUNGE));
    expect(participants.map((participant) => participant.link?.state ?? null)).not.toContain(
      "dialing",
    );
    const paths = participants.flatMap((participant) =>
      participant.link?.state === "connected" ? [participant.link.path] : [],
    );
    expect(paths).toContain("relayed");

    for (let frame = 0; frame < 10; frame += 1) backend.tick();
    const deliver = (name: string) => {
      const handler = registeredHandler(name);
      for (const entry of emitted.filter((candidate) => candidate.event === name)) {
        handler({ payload: entry.payload });
      }
    };
    deliver(SCOPED_VOICE_SPEAKING_EVENT);
    deliver(SCOPED_VOICE_CHANGED_EVENT);
    expect(onChanged).toHaveBeenCalledWith({ kind: "links" });
    expect(onSpeaking).toHaveBeenCalledTimes(10);
    const speakers = new Set(
      onSpeaking.mock.calls.flatMap((call) =>
        (call[0] as ScopedVoiceSpeakers).speakers.map((speaker) => speaker.accountId),
      ),
    );
    expect(speakers).toContain(previewIds.account("aiko"));
    expect(speakers).toContain(LOCAL);
    expect(speakers).not.toContain(previewIds.account("kenji"));
    expect(speakers).not.toContain(previewIds.account("elif"));

    expect(await scopedVoiceSetFlags(true, false)).toMatchObject({
      channel: { muted: true, deafened: false },
    });
    await scopedVoiceSetPushToTalk(true);
    await scopedVoiceSetFlags(false, false);
    expect(await scopedVoiceSetTransmit(true)).toEqual({ transmitting: true });
    const devices = await scopedVoiceDevices();
    await scopedVoiceSelectDevices(devices.inputs[1]?.deviceId ?? null, null);
    expect((await scopedVoiceLeave()).channel).toBeNull();
    expect(await scopedVoiceSpeakers()).toEqual({ spaceId: null, channelId: null, speakers: [] });
  });
});

describe("preview scenarios", () => {
  it("resolves unknown names to the default scenario", () => {
    expect(resolvePreviewScenario(null)).toBe("default");
    expect(resolvePreviewScenario("nope")).toBe("default");
    expect(resolvePreviewScenario("offline")).toBe("offline");
  });

  it("gives a new account no Spaces and a new Space no messages", async () => {
    installScenario("empty");
    expect((await scopedListSpaces()).spaces).toEqual([]);
    const empty = buildPreviewWorld("empty").snapshot;
    expect(empty.account.state === "ready" ? empty.account.contacts : null).toEqual([]);

    installScenario("new-space");
    const { spaces } = await scopedListSpaces();
    expect(spaces.map((space) => space.name)).toEqual(["Sunday Hikes"]);
    const [only] = spaces;
    if (only === undefined) throw new Error("no Space");
    const { channels } = await scopedSpaceChannels(only.spaceId);
    for (const channel of channels.filter((candidate) => candidate.channelType === "text")) {
      expect(await allMessages(only.spaceId, channel.channelId)).toEqual([]);
    }
  });

  it("starts the voice-connected scenario in the Lounge with the voice panel's state", async () => {
    installScenario("voice-connected");
    expect((await scopedVoiceState()).channel).toEqual({
      spaceId: TOKYO,
      channelId: TOKYO_LOUNGE,
      muted: false,
      deafened: false,
    });
    const { participants } = await scopedVoiceParticipants(TOKYO, TOKYO_LOUNGE);
    expect(participants.filter((participant) => participant.isLocal)).toHaveLength(1);
    expect(buildPreviewWorld("voice-connected").defaultRoute).toBe(
      `/spaces/${TOKYO}/channels/${TOKYO_GENERAL}`,
    );
  });

  it("fails scoped reads with typed codes in the error scenario", async () => {
    installScenario("error");
    expect((await scopedListSpaces()).spaces).toHaveLength(5);
    await expect(scopedSpaceChannels(TOKYO)).rejects.toEqual({
      code: "scoped_storage_unavailable",
    });
    await expect(scopedChannelMessages(TOKYO, TOKYO_GENERAL, null, 20)).rejects.toEqual({
      code: "scoped_internal",
    });
    await expect(getMailboxSettings()).rejects.toEqual({ code: "mailbox_settings_unavailable" });
  });

  it("takes the network down in the offline scenario", async () => {
    const { runScheduled } = installScenario("offline");
    const world = buildPreviewWorld("offline");
    expect(world.snapshot.backend.network.state).toBe("error");
    expect(world.snapshot.backend.mailbox.state).toBe("degraded");
    await expect(scopedVoiceJoin(TOKYO, TOKYO_LOUNGE)).rejects.toEqual({
      code: "scoped_network_unavailable",
    });
    expect(await getMailboxSettings()).toMatchObject({
      operatorAvailable: false,
      fallbackReason: "operator_unavailable",
    });
    await scopedSendMessage(TOKYO, TOKYO_GENERAL, "Are you there?");
    runScheduled();
    const [newest] = (await scopedChannelMessages(TOKYO, TOKYO_GENERAL, null, 1)).messages;
    expect(newest?.delivery).toBe("sent");
  });

  it("selects the onboarding, loading and startup variants", () => {
    expect(buildPreviewWorld("onboarding").snapshot.account.state).toBe("uninitialized");
    expect(buildPreviewWorld("loading").delayMs).toBeGreaterThan(0);
    expect(buildPreviewWorld("loading", { delayMs: 250 }).delayMs).toBe(250);
    expect(buildPreviewWorld("default").delayMs).toBe(0);
    expect(buildPreviewWorld("startup").holdSnapshot).toBe(true);
  });

  it("adds the crowd fixture's 30 Spaces, including the 500-member one, only when asked", async () => {
    installScenario("default");
    expect((await scopedListSpaces()).spaces).toHaveLength(5);

    installScenario("default", { crowd: true });
    const { spaces } = await scopedListSpaces();
    expect(spaces).toHaveLength(35);
    const names = spaces.map((space) => space.name);
    expect(names).toContain("Book Club");
    expect(names).toContain("Aile");
    const large = spaces.find((space) => space.name === "Five Hundred");
    if (large === undefined) throw new Error("no Five Hundred Space");
    expect((await scopedSpaceMembers(large.spaceId)).members).toHaveLength(500);
    expect(await allMessages(large.spaceId, previewIds.channel("crowd-large-space", "general"))).toHaveLength(
      600,
    );
  });

  it("resolves a catalogue id to its world and route, and a bare world name to itself", () => {
    const entry = resolveCatalogueScenario("spaces-text");
    expect(entry.world).toBe("default");
    expect(entry.route).toContain("/spaces/");
    expect(resolveCatalogueScenario("offline")).toEqual({ id: "offline", world: "offline" });
    expect(resolveCatalogueScenario("not-a-real-id")).toEqual({ id: "default", world: "default" });
  });
});

/** The joiner pairing snapshot on an `AppSnapshot`, or `null` once the account is past "uninitialized". */
function pairingOf(snapshot: AppSnapshot): JoinerPairingSnapshot | null {
  return snapshot.account.state === "uninitialized" ? snapshot.account.pairing : null;
}

/** The session id of a "waiting" pairing snapshot; throws otherwise, so a test fails loudly instead of on a later `null`. */
function waitingSessionId(snapshot: AppSnapshot): string {
  const pairing = pairingOf(snapshot);
  if (pairing?.state !== "waiting") throw new Error("expected a waiting pairing session");
  return pairing.session_id;
}

describe("preview device pairing", () => {
  it("starts a session waiting with a code and an expiry, then steps to installed and ready", async () => {
    installScenario("onboarding");
    const started = await startDevicePairing();
    expect(pairingOf(started)).toMatchObject({ state: "waiting", pairing_code: expect.any(String) });
    const sessionId = waitingSessionId(started);
    const waiting = pairingOf(started);
    if (waiting?.state === "waiting") expect(waiting.expires_at_ms).toBeGreaterThan(Date.now());

    const catchingUp = await resumeDevicePairing(sessionId);
    expect(pairingOf(catchingUp)?.state).toBe("catching_up");
    const installing = await resumeDevicePairing(sessionId);
    expect(pairingOf(installing)?.state).toBe("installing");
    const ready = await resumeDevicePairing(sessionId);
    expect(ready.account.state).toBe("ready");
    if (ready.account.state === "ready") {
      expect(ready.account.profile?.displayName).toBe("Paired account");
    }

    // The session is gone once paired: resuming it now is refused.
    await expect(resumeDevicePairing(sessionId)).rejects.toEqual({ code: "pairing_session_not_found" });
  });

  it("plays the expired, failed, recovery and discard-required scripts on request", async () => {
    const { pairing } = installScenario("onboarding");

    pairing.setNextPairingScript("expired");
    const expiredStart = pairingOf(await startDevicePairing());
    expect(expiredStart?.state).toBe("waiting");
    if (expiredStart?.state === "waiting") expect(expiredStart.expires_at_ms).toBeLessThan(Date.now());

    pairing.setNextPairingScript("failed");
    const failedSession = waitingSessionId(await startDevicePairing());
    expect(pairingOf(await resumeDevicePairing(failedSession))).toMatchObject({
      state: "failed",
      reason: "timed_out",
    });

    pairing.setNextPairingScript("recovery");
    const recoverySession = waitingSessionId(await startDevicePairing());
    expect(pairingOf(await resumeDevicePairing(recoverySession))).toMatchObject({
      state: "recovery",
      history_unavailable: false,
      reason: "interrupted",
    });

    pairing.setNextPairingScript("discardRequired");
    const discardSession = waitingSessionId(await startDevicePairing());
    expect(pairingOf(await resumeDevicePairing(discardSession))).toMatchObject({
      state: "discard_required",
      discard_started: false,
      reason: "interrupted",
    });
  });

  it("shows cancelling once, then returns to the entry screen on a second cancel", async () => {
    installScenario("onboarding");
    const sessionId = waitingSessionId(await startDevicePairing());

    const cancelling = await cancelDevicePairing(sessionId);
    expect(pairingOf(cancelling)?.state).toBe("cancelling");

    const entry = await cancelDevicePairing(sessionId);
    expect(entry.account).toEqual({ state: "uninitialized", pairing: null });
  });

  it("refuses resume and cancel for an unknown session", async () => {
    installScenario("onboarding");
    await expect(resumeDevicePairing("not-a-real-session")).rejects.toEqual({
      code: "pairing_session_not_found",
    });
    await expect(cancelDevicePairing("not-a-real-session")).rejects.toEqual({
      code: "pairing_session_not_found",
    });
  });

  it("gives commandErrorCode something it can read on a refusal", async () => {
    installScenario("onboarding");
    try {
      await resumeDevicePairing("not-a-real-session");
      throw new Error("expected a rejection");
    } catch (cause) {
      expect(commandErrorCode(cause)).toBe("pairing_session_not_found");
    }
  });
});

describe("preview direct messages", () => {
  it("keeps one history per friend and appends a sent message", async () => {
    const host: PreviewHost = {
      emit: () => {},
      revision: () => 12,
      accountId: () => LOCAL,
      deviceId: () => previewIds.localDeviceId,
    };
    const backend = createDirectMessageBackend(buildPreviewWorld("default"), host);
    const page = async (peer: string) =>
      (await backend.invoke("get_conversation_page", {
        peerAccountId: peer,
        beforeSeq: null,
      })) as ConversationPageResponse;
    const aiko = previewIds.account("aiko");
    const kenji = previewIds.account("kenji");
    const aikoPage = await page(aiko);
    const kenjiPage = await page(kenji);
    expect(aikoPage.messages[0]?.text).not.toBe(kenjiPage.messages[0]?.text);
    expect(aikoPage.messages.every((message) => message.peerAccountId === aiko)).toBe(true);
    await backend.invoke("send_packet", {
      peerAccountId: aiko,
      contentType: "text/plain; charset=utf-8",
      payload: Array.from(new TextEncoder().encode("On my way")),
    });
    const [newest] = (await page(aiko)).messages;
    expect(newest).toMatchObject({ direction: "outgoing", text: "On my way" });
  });
});
