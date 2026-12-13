import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildPreviewWorld,
  createDirectMessageBackend,
  createPairingBackend,
  createScopedBackend,
  MOCKUP_EXPERIENCE_KEYS,
  MOCKUP_EXPERIENCES,
  previewIds,
  resolveCatalogueScenario,
  resolvePreviewScenario,
  type DirectMessageDeliveryMock,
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
  type ActivityItemSnapshot,
  type AppSnapshot,
  type ConversationPageResponse,
  type JoinerPairingSnapshot,
} from "../bridge/backend";
import { getMailboxSettings, setMailboxSettings } from "../bridge/mailboxSettingsBridge";
import {
  getRelaySettings,
  RELAY_STATUS_CHANGED_EVENT,
  setRelaySettings,
  testRelay,
} from "../bridge/relaySettingsBridge";
import {
  previewScopedAttachment,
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
import { scopedChooseJoinHistory, scopedHistoryPolicy, scopedSetHistoryPolicy } from "../bridge/scopedHistoryBridge";
import { SCOPED_PERMISSIONS } from "../bridge/scopedValidation";
import {
  scopedCancelInvite,
  scopedCreateInviteLink,
  scopedRedeemInviteLink,
} from "../bridge/scopedInvitesBridge";
import {
  scopedApproveJoinRequest,
  scopedCreateJoinLink,
  scopedDenyJoinRequest,
  scopedJoinLinks,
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
  scopedSpaceBans,
  scopedSpaceModeration,
  scopedUnbanMember,
} from "../bridge/scopedModerationBridge";
import {
  scopedAcceptOwnership,
  scopedAppointAdmin,
  scopedAssignRole,
  scopedCloseOwnershipOffer,
  scopedDefineRole,
  scopedDeleteRole,
  scopedOfferOwnership,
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
  scopedSpaceMembersPage,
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
import { lineColor, personOf } from "../shared/experiences/night/palettes";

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
const HUB_DEV = previewIds.space("hub-dev");
const HUB_DEV_RELEASES = previewIds.channel("hub-dev", "releases");
const LOCAL = previewIds.localAccountId;

interface Emitted {
  event: string;
  payload: unknown;
}

/** Puts the scenario's scoped backend behind the mocked `invoke`; `runScheduled` lands its later effects. */
function installScenario(scenario: PreviewScenarioName, options?: { crowd?: boolean; voiceIdle?: boolean }) {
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
  it('grants the current permission contract to fixture owners/admins',async()=>{
    installScenario('default');
    const {spaces}=await scopedListSpaces();
    expect(spaces.find(space=>space.spaceId===TOKYO)?.permissions).toEqual([...SCOPED_PERMISSIONS]);
  });
  it('accepts a joining account history choice before membership exists',async()=>{
    installScenario('empty');
    for(const history of ['last_7_days','last_30_days','last_90_days','all'] as const) {
      await expect(scopedChooseJoinHistory(TOKYO,history)).resolves.toBeUndefined();
    }
  });
  it("answers every read of every Space in a shape its bridge parses", async () => {
    installScenario("default");
    const { spaces } = await scopedListSpaces();
    expect(spaces.map((space) => space.name)).toEqual([
      "Tokyo Crew",
      "Istanbul",
      "Yappers Dev",
      "Night Owls",
      "Film Club",
    ]);
    for (const space of spaces) {
      const { channels } = await scopedSpaceChannels(space.spaceId);
      await scopedSpaceMembersPage(space.spaceId, null, 500);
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

  it("states a member's profile photo as a mark, never as bytes (test round 1, T9)", async () => {
    installScenario("default");
    const members = (await scopedSpaceMembersPage(TOKYO, null, 500)).members;
    const mark = (key: string) => {
      const member = members.find((entry) => entry.accountId === previewIds.account(key));
      return member === undefined ? undefined : [member.hasAvatar, member.profileRevision];
    };
    // Friends with a photo state it and the revision of the card it came with.
    expect(mark("aiko")).toEqual([true, 2]);
    expect(mark("kenji")).toEqual([true, 2]);
    // One without a photo keeps its initials, and its card is not held.
    expect(mark("elif")).toEqual([false, null]);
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
    expect(newest?.content).toEqual({
      kind: "available",
      text: "Leaving now!",
      attachments: [],
      gif: null,
      gifInvalid: false,
      sticker: null,
    });
    expect(newest?.delivery).toBe("sent");
    expect(emitted).toContainEqual({
      event: "app-state-changed",
      payload: {
        revision: 12,
        accountId: LOCAL,
        sessionId: 1,
        full: false,
        fullCause: null,
        scopes: [{ kind: "spaceChannel", spaceId: TOKYO, channelId: TOKYO_GENERAL }],
      },
    });
    runScheduled();
    const [delivered] = (await scopedChannelMessages(TOKYO, TOKYO_GENERAL, null, 1)).messages;
    expect(delivered?.delivery).toBe("delivered");
  });

  it("receives another member's message: it counts as unread until the channel is read, and tells the app", async () => {
    const { backend, emitted } = installScenario("default");
    const unreadOf = async (channelId: string) =>
      (await scopedSpaceChannels(TOKYO)).channels.find((channel) => channel.channelId === channelId)
        ?.unreadCount;
    const before = await unreadOf(TOKYO_GENERAL);
    const kenji = previewIds.account("kenji");

    await backend.invoke("preview_receive_message", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
      authorAccountId: kenji,
      text: "See you at 8",
    });

    expect(await unreadOf(TOKYO_GENERAL)).toBe((before ?? 0) + 1);
    const [newest] = (await scopedChannelMessages(TOKYO, TOKYO_GENERAL, null, 1)).messages;
    expect(newest).toMatchObject({
      authorAccountId: kenji,
      content: { kind: "available", text: "See you at 8" },
      delivery: null,
    });
    expect(emitted).toContainEqual({
      event: "app-state-changed",
      payload: {
        revision: 12,
        accountId: LOCAL,
        sessionId: 1,
        full: false,
        fullCause: null,
        scopes: [{ kind: "spaceChannel", spaceId: TOKYO, channelId: TOKYO_GENERAL }],
      },
    });

    await scopedMarkChannelRead(TOKYO, TOKYO_GENERAL, newest?.createOperationId ?? "");
    expect(await unreadOf(TOKYO_GENERAL)).toBe(0);
  });

  it("counts a voice channel's message without keeping one, up to the cap", async () => {
    const { backend } = installScenario("default");
    const unreadOf = async () =>
      (await scopedSpaceChannels(TOKYO)).channels.find((channel) => channel.channelId === TOKYO_LOUNGE)
        ?.unreadCount;
    expect(await unreadOf()).toBe(0);
    for (let count = 0; count < 103; count += 1) {
      await backend.invoke("preview_receive_message", {
        spaceId: TOKYO,
        channelId: TOKYO_LOUNGE,
        authorAccountId: previewIds.account("aiko"),
      });
    }
    expect(await unreadOf()).toBe(100);
  });

  it("refuses the local account as the author of a received message, and an empty text", async () => {
    const { backend } = installScenario("default");
    const message = { spaceId: TOKYO, channelId: TOKYO_GENERAL, text: "hi" };
    await expect(
      backend.invoke("preview_receive_message", { ...message, authorAccountId: LOCAL }),
    ).rejects.toEqual({ code: "scoped_not_member" });
    await expect(
      backend.invoke("preview_receive_message", {
        ...message,
        authorAccountId: previewIds.account("aiko"),
        text: "   ",
      }),
    ).rejects.toEqual({ code: "scoped_invalid_input" });
  });

  it("edits and deletes the local account's own message and refuses another's edit", async () => {
    installScenario("default");
    const sent = await scopedSendMessage(TOKYO, TOKYO_GENERAL, "tpyo");
    await scopedEditMessage(TOKYO, TOKYO_GENERAL, sent.operationId, "typo");
    let [newest] = (await scopedChannelMessages(TOKYO, TOKYO_GENERAL, null, 1)).messages;
    expect(newest?.edited).toBe(true);
    expect(newest?.content).toEqual({
      kind: "available",
      text: "typo",
      attachments: [],
      gif: null,
      gifInvalid: false,
      sticker: null,
    });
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
      "manual",
      { fileName: attachment.fileName, mediaType: attachment.mediaType, plaintextBytes: attachment.plaintextBytes },
    );
    expect(fetched.fetched).toBe(true);
    expect(fetched.contentId).not.toBeNull();
    const exported = await scopedExportAttachment(
      TOKYO,
      TOKYO_GENERAL,
      withItinerary.createOperationId,
      attachment.originOperationId,
      { fileName: attachment.fileName, mediaType: attachment.mediaType, plaintextBytes: attachment.plaintextBytes },
    );
    expect(exported?.fileBytes).toBe(attachment.plaintextBytes);
  });

  it("previews a downloaded attachment as raw bytes and refuses one that is not downloaded", async () => {
    installScenario("default");
    const attachments = (await allMessages(TOKYO, TOKYO_GENERAL)).flatMap((message) =>
      message.content.kind === "available"
        ? message.content.attachments.map((attachment) => ({ message, attachment }))
        : [],
    );
    const downloaded = attachments.find(({ attachment }) => attachment.state === "available");
    const missing = attachments.find(({ attachment }) => attachment.state === "not_downloaded");
    if (downloaded === undefined || missing === undefined) throw new Error("no attachments to preview");
    const bytes = await previewScopedAttachment(
      TOKYO,
      TOKYO_GENERAL,
      downloaded.message.createOperationId,
      downloaded.attachment.originOperationId,
    );
    expect([...new Uint8Array(bytes).subarray(1, 4)]).toEqual([0x50, 0x4e, 0x47]);
    await expect(
      previewScopedAttachment(
        TOKYO,
        TOKYO_GENERAL,
        missing.message.createOperationId,
        missing.attachment.originOperationId,
      ),
    ).rejects.toEqual({ code: "scoped_attachment_not_downloaded" });
  });
});

describe("preview scoped backend writes", () => {
  it.each(["invite_only", "approval", "open"] as const)("creates with %s before any settings write", async (policy) => {
    installScenario("default");
    const { spaceId } = await scopedCreateSpace("Hikes", policy);
    expect(await scopedJoinPolicy(spaceId)).toEqual({ policy });
    const link = scopedCreateJoinLink(spaceId, { expiresInMs: null, maxUses: null, requiresApproval: false });
    if (policy === "invite_only") await expect(link).rejects.toBeDefined();
    else expect((await link).linkText).toBeTruthy();
  });

  it("creates Spaces, channels and categories and moves channels between them", async () => {
    installScenario("default");
    const created = await scopedCreateSpace("Board Games", "approval");
    expect((await scopedListSpaces()).spaces.map((space) => space.spaceId)).toContain(
      created.spaceId,
    );
    // Plan slice T15: a new Space starts with the backend's two channels, and reports no failure.
    expect(created.defaultChannelsErrorCode).toBeNull();
    expect(
      (await scopedSpaceChannels(created.spaceId)).channels.map(
        (channel) => `${channel.name}:${channel.channelType}`,
      ),
    ).toEqual(["general-chat:text", "general-voice:voice"]);
    const roleId = previewIds.role("tokyo", "organizer");
    const members = (await scopedSpaceMembersPage(TOKYO, null, 500)).members;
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
    const styled = { color: 0x3498db, badge: "crossed-swords", hoist: true };
    const { roleId } = await scopedDefineRole(
      TOKYO,
      "Moderator",
      ["view_channel", "kick"],
      styled,
    );
    let roles = (await scopedSpaceRoles(TOKYO)).roles;
    expect(roles.find((role) => role.roleId === roleId)).toMatchObject(styled);
    const plain = { color: null, badge: null, hoist: false };
    await scopedUpdateRole(TOKYO, roleId, "Mods", ["kick", "view_channel", "ban"], plain);
    await scopedAssignRole(TOKYO, roleId, noah);
    roles = (await scopedSpaceRoles(TOKYO)).roles;
    expect(roles.find((role) => role.roleId === roleId)).toMatchObject({
      name: "Mods",
      permissions: ["ban", "kick", "view_channel"],
      ...plain,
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
      (await scopedSpaceMembersPage(ISTANBUL, null, 500)).members.find((member) => member.accountId === mert)
        ?.isAdmin,
    ).toBe(true);
    await scopedRemoveAdmin(ISTANBUL, mert);
  });

  it("opens, closes and accepts an ownership offer through the real role read", async () => {
    installScenario("default");
    const mert = previewIds.account("mert");
    const offered = await scopedOfferOwnership(ISTANBUL, mert, "pw");
    let offers = (await scopedSpaceRoles(ISTANBUL)).offers;
    expect(offers).toEqual([
      { offerId: offered.operationId, heirAccountId: mert, mine: false, byMe: true },
    ]);
    await expect(scopedOfferOwnership(TOKYO, mert, "pw")).rejects.toEqual({
      code: "scoped_ownership_offer_not_owner",
    });
    await scopedCloseOwnershipOffer(ISTANBUL, offers[0]!.offerId, "pw");
    offers = (await scopedSpaceRoles(ISTANBUL)).offers;
    expect(offers).toEqual([]);

    installScenario("ownership-offer-heir");
    offers = (await scopedSpaceRoles(TOKYO)).offers;
    expect(offers).toHaveLength(1);
    expect(offers[0]).toMatchObject({ mine: true, byMe: false });
    await scopedAcceptOwnership(TOKYO, offers[0]!.offerId, "pw");
    offers = (await scopedSpaceRoles(TOKYO)).offers;
    expect(offers).toEqual([]);
    const tokyo = (await scopedListSpaces()).spaces.find((space) => space.spaceId === TOKYO);
    expect(tokyo?.isOwner).toBe(true);
  });

  it("keeps preview role assignments aligned with the owner and Admin hierarchy", async () => {
    installScenario("default");
    const { roleId } = await scopedDefineRole(TOKYO, "Crew badge", ["view_channel"], {
      color: null, badge: null, hoist: false,
    });
    await scopedAssignRole(TOKYO, roleId, LOCAL);
    expect((await scopedSpaceMembersPage(TOKYO, null, 500)).members.find((member) => member.isLocal)?.roleIds).toContain(roleId);
    const owner = (await scopedSpaceMembersPage(TOKYO, null, 500)).members.find((member) => member.isOwner);
    if (owner === undefined) throw new Error("missing owner");
    await expect(scopedAssignRole(TOKYO, roleId, owner.accountId)).rejects.toEqual({ code: "scoped_rejected" });
    await scopedUnassignRole(TOKYO, roleId, LOCAL);

    const ownRole = await scopedDefineRole(ISTANBUL, "Local badge", ["view_channel"], {
      color: null, badge: null, hoist: false,
    });
    await scopedAssignRole(ISTANBUL, ownRole.roleId, LOCAL);
    const mert = previewIds.account("mert");
    await scopedAppointAdmin(ISTANBUL, mert);
    await scopedAssignRole(ISTANBUL, ownRole.roleId, mert);
    await scopedRemoveAdmin(ISTANBUL, mert);
    const formerAdmin = (await scopedSpaceMembersPage(ISTANBUL, null, 500)).members.find((member) => member.accountId === mert);
    expect(formerAdmin?.isAdmin).toBe(false);
    expect(formerAdmin?.roleIds).toContain(ownRole.roleId);
    await scopedUnassignRole(ISTANBUL, ownRole.roleId, LOCAL);
  });

  it("grants and revokes channel access, and moderates members", async () => {
    installScenario("default");
    const noah = (await scopedSpaceMembersPage(TOKYO, null, 500)).members.find(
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

    await scopedBanMember(TOKYO, noah.accountId, null);
    expect((await scopedSpaceBans(TOKYO)).map((ban) => ban.accountId)).toContain(noah.accountId);
    let moderation = await scopedSpaceModeration(TOKYO);
    await scopedUnbanMember(TOKYO, noah.accountId);
    await scopedKickMember(TOKYO, previewIds.account("mert"));
    const members = (await scopedSpaceMembersPage(TOKYO, null, 500)).members.map((member) => member.accountId);
    expect(members).not.toContain(noah.accountId);
    expect(members).not.toContain(previewIds.account("mert"));
    moderation = await scopedSpaceModeration(ISTANBUL);
    expect(moderation.canLeave).toBe(false);
    await scopedLeaveSpace(previewIds.space("hub-dev"));
    expect((await scopedListSpaces()).spaces.map((space) => space.name)).not.toContain("Yappers Dev");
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
    const { linkText } = await scopedCreateJoinLink(ISTANBUL, {
      expiresInMs: null,
      maxUses: 5,
      requiresApproval: false,
    });
    expect((await scopedJoinLinks(ISTANBUL)).links[0]).toMatchObject({ maxUses: 5, own: true });
    await expect(scopedRedeemJoinLink(linkText, "Deniz", null)).resolves.toEqual({
      outcome: "joined",
      spaceId: ISTANBUL,
    });
    await scopedApproveJoinRequest(TOKYO, previewIds.account("hana"));
    for (const person of ["riku", "ada", "aiko-new"]) {
      await expect(scopedDenyJoinRequest(TOKYO, previewIds.account(person))).resolves.toEqual({
        removed: true,
      });
    }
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
    const source = {storeId:Array(16).fill(12),serviceKey:Array(32).fill(13),catalogEntry:[0]};
    const custom = await setMailboxSettings({ choice: "custom", sources:[source] });
    expect(custom).toMatchObject({status:"configured",choice:"custom",customSources:[source]});
    expect(custom.configuredStores).toContain("0c".repeat(16));
    expect(custom.configuredStores).toHaveLength(2);
    const operator = await setMailboxSettings({ choice: "operator" });
    expect(operator).toMatchObject({ choice: "operator", customSources:null });
  });

  it("switches the relay choice, tests a relay and reports the status", async () => {
    const { emitted, runScheduled } = installScenario("default");
    expect(await getRelaySettings()).toEqual({
      choice: "default",
      urls: [],
      pkarr: null,
      status: { kind: "default", home: null, seq: 1 },
      applies: true,
    });
    await expect(testRelay("https://relay.example.org")).resolves.toEqual({
      ok: true,
      connectMs: 284,
      error: null,
    });
    await expect(testRelay("relay.example.org")).resolves.toMatchObject({ error: "invalid_url" });
    await expect(
      setRelaySettings({ choice: "custom", urls: ["https://a.example.org", "ftp://b.example.org"] }),
    ).rejects.toEqual({ code: "relay_url_invalid", entry: 1 });
    const custom = await setRelaySettings({ choice: "custom", urls: ["https://Relay.example.org"] });
    expect(custom).toMatchObject({
      choice: "custom",
      urls: ["https://relay.example.org/"],
      status: { kind: "custom_connecting", home: null, seq: 2 },
    });
    runScheduled();
    expect((await getRelaySettings()).status).toEqual({
      kind: "custom",
      home: "https://relay.example.org/",
      seq: 3,
    });
    expect(
      emitted
        .filter((entry) => entry.event === RELAY_STATUS_CHANGED_EVENT)
        .map((entry) => (entry.payload as { status: { kind: string } }).status.kind),
    ).toEqual(["custom_connecting", "custom"]);
    expect(await setRelaySettings({ choice: "default" })).toMatchObject({
      choice: "default",
      urls: [],
      status: { kind: "default", home: null, seq: 4 },
    });
  });
});

// The wave-3 commands below have no typed bridge wrapper yet (P0's brief:
// backend-dto-contract.md), so their tests call `backend.invoke` directly --
// the same primitive a wrapper would use -- rather than importing one that
// does not exist. `archived`, `topic`/`pinnedCount` and `reactions`/`pinned`
// now land straight on `scoped_list_spaces`/`scoped_space_channels`/
// `scoped_channel_messages` themselves (scoped-spaces.mjs/
// scoped-messages.mjs), so the tests below read those typed wrappers rather
// than a separate settings/marks command.
describe("preview scoped backend channel and Space settings", () => {
  it("updates and clears a channel's topic and name, needing manage_channels", async () => {
    const { backend } = installScenario("default");
    const channelOf = async (channelId: string) =>
      (await scopedSpaceChannels(TOKYO)).channels.find(
        (channel) => channel.channelId === channelId,
      );
    expect(await channelOf(TOKYO_GENERAL)).toMatchObject({
      topic: "Trip planning, food and everyday chatter for the crew",
      pinnedCount: 2,
    });
    await backend.invoke("scoped_update_channel", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
      name: "chat",
      topic: "New topic",
    });
    expect(await channelOf(TOKYO_GENERAL)).toMatchObject({
      name: "chat",
      topic: "New topic",
      pinnedCount: 2,
    });
    await backend.invoke("scoped_update_channel", { spaceId: TOKYO, channelId: TOKYO_GENERAL, topic: "" });
    expect(await channelOf(TOKYO_GENERAL)).toMatchObject({ topic: null, pinnedCount: 2 });
    const created = await scopedCreateChannel(TOKYO, "asks", { kind: "open" }, "text");
    expect(await channelOf(created.channelId)).toMatchObject({ topic: null, pinnedCount: 0 });
    await expect(
      backend.invoke("scoped_update_channel", { spaceId: HUB_DEV, channelId: HUB_DEV_RELEASES, name: "x" }),
    ).rejects.toEqual({ code: "scoped_rejected" });
  });

  it("deletes a channel; an open view of it then reads not found, and clears voice if it was joined", async () => {
    const { backend } = installScenario("voice-connected");
    await backend.invoke("scoped_delete_channel", { spaceId: TOKYO, channelId: TOKYO_LOUNGE });
    const { channels } = await scopedSpaceChannels(TOKYO);
    expect(channels.map((channel) => channel.channelId)).not.toContain(TOKYO_LOUNGE);
    await expect(scopedVoiceParticipants(TOKYO, TOKYO_LOUNGE)).rejects.toEqual({
      code: "scoped_not_found",
    });
    expect((await scopedVoiceState()).channel).toBeNull();
  });

  it("renames and deletes a Space; the owner's own deleted Space disappears, a non-owner is refused", async () => {
    const { backend } = installScenario("default");
    await backend.invoke("scoped_rename_space", { spaceId: ISTANBUL, name: "Istanbul Crew" });
    const renamed = (await scopedListSpaces()).spaces.find((space) => space.spaceId === ISTANBUL);
    expect(renamed).toMatchObject({ name: "Istanbul Crew", archived: false });

    await expect(backend.invoke("scoped_delete_space", { spaceId: TOKYO })).rejects.toEqual({
      code: "scoped_rejected",
    });
    await backend.invoke("scoped_delete_space", { spaceId: ISTANBUL });
    expect((await scopedListSpaces()).spaces.map((space) => space.spaceId)).not.toContain(ISTANBUL);
  });

  it("lets the owner delete a Space from another device: a member lists it archived until it leaves", async () => {
    const { backend, emitted } = installScenario("voice-connected");
    await backend.invoke("preview_owner_deletes_space", { spaceId: TOKYO });

    const listed = (await scopedListSpaces()).spaces.find((space) => space.spaceId === TOKYO);
    expect(listed).toMatchObject({ archived: true, isOwner: false, isMember: true });
    expect(emitted).toContainEqual({
      event: "app-state-changed",
      payload: {
        revision: 12,
        accountId: LOCAL,
        sessionId: 1,
        full: false,
        fullCause: null,
        scopes: [{ kind: "spaceList" }, { kind: "space", spaceId: TOKYO }],
      },
    });
    // The backend drops a call in a deleted Space.
    expect((await scopedVoiceState()).channel).toBeNull();

    await scopedLeaveSpace(TOKYO);
    expect((await scopedListSpaces()).spaces.map((space) => space.spaceId)).not.toContain(TOKYO);
  });

  it("refuses to delete, as its owner, a Space this device owns", async () => {
    const { backend } = installScenario("default");
    await expect(backend.invoke("preview_owner_deletes_space", { spaceId: ISTANBUL })).rejects.toEqual({
      code: "scoped_rejected",
    });
  });
});

describe("a mockup's #chat, drawn mid-conversation", () => {
  it("offers older history that never arrives, so no channel start block shows", async () => {
    installScenario("mockup-sky");
    const space = previewIds.space("sky-tokyo");
    const general = previewIds.channel("sky-tokyo", "general");
    const newest = await scopedChannelMessages(space, general, null, 50);
    expect(newest.messages.length).toBeGreaterThan(0);
    expect(newest.nextCursor).not.toBeNull();
    const older = scopedChannelMessages(space, general, newest.nextCursor, 50);
    const settled = await Promise.race([
      older.then(() => "arrived"),
      new Promise<string>((resolve) => setTimeout(() => resolve("pending"), 50)),
    ]);
    expect(settled).toBe("pending");
  });

  it("keeps every other channel's history ending at its true start", async () => {
    installScenario("mockup-sky");
    const space = previewIds.space("sky-tokyo");
    const photos = previewIds.channel("sky-tokyo", "photos");
    expect((await scopedChannelMessages(space, photos, null, 50)).nextCursor).toBeNull();
  });
});

describe("preview scoped backend reactions and pins", () => {
  it("mirrors the mockups' own reaction data on the message itself", async () => {
    installScenario("mockup-relay");
    const relaySpace = previewIds.space("relay-tky");
    const relayGeneral = previewIds.channel("relay-tky", "general");
    // The mockup's #chat is drawn mid-conversation: its first page is all there is to read.
    const page = await scopedChannelMessages(relaySpace, relayGeneral, null, 50);
    const jonas = page.messages.find(
      (message) => message.authorAccountId === previewIds.account("relay-jonas"),
    );
    if (jonas === undefined) throw new Error("no message from relay-jonas");
    expect(jonas.reactions).toEqual([
      { emoji: "🔥", count: 4, reactedByMe: true },
      { emoji: "🙏", count: 2, reactedByMe: false },
    ]);
    expect(jonas.pinned).toBe(false);
  });

  it("reacts to a message, toggles the reaction off, and lists reactors", async () => {
    const { backend } = installScenario("default");
    const sent = await scopedSendMessage(TOKYO, TOKYO_GENERAL, "Reacting to this");
    const reactionsOf = async () =>
      (await allMessages(TOKYO, TOKYO_GENERAL)).find(
        (message) => message.messageId === sent.messageId,
      )?.reactions;

    await backend.invoke("scoped_set_reaction", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
      messageId: sent.messageId,
      emoji: "❤",
      present: true,
    });
    expect(await reactionsOf()).toEqual([{ emoji: "❤", count: 1, reactedByMe: true }]);
    const { accountIds } = (await backend.invoke("scoped_message_reactors", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
      messageId: sent.messageId,
      emoji: "❤",
      limit: 10,
    })) as { accountIds: string[] };
    expect(accountIds).toEqual([LOCAL]);

    await backend.invoke("scoped_set_reaction", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
      messageId: sent.messageId,
      emoji: "❤",
      present: false,
    });
    expect(await reactionsOf()).toEqual([]);

    await expect(
      backend.invoke("scoped_set_reaction", {
        spaceId: TOKYO,
        channelId: TOKYO_GENERAL,
        messageId: sent.messageId,
        emoji: "",
        present: true,
      }),
    ).rejects.toEqual({ code: "scoped_invalid_input" });
    await expect(
      backend.invoke("scoped_set_reaction", {
        spaceId: TOKYO,
        channelId: TOKYO_GENERAL,
        messageId: "0".repeat(64),
        emoji: "❤",
        present: true,
      }),
    ).rejects.toEqual({ code: "scoped_not_found" });
  });

  it("lets a read-only announcement reader react", async () => {
    const { backend } = installScenario("default");
    const releaseNote = (await allMessages(HUB_DEV, HUB_DEV_RELEASES)).find(
      (message) => message.authorAccountId === previewIds.account("yusuf"),
    );
    if (releaseNote === undefined) throw new Error("no message in #releases");
    const hubDevChannels = (await scopedSpaceChannels(HUB_DEV)).channels;
    expect(hubDevChannels.find((channel) => channel.channelId === HUB_DEV_RELEASES)?.mode).toBe(
      "read_only",
    );
    await backend.invoke("scoped_set_reaction", {
      spaceId: HUB_DEV,
      channelId: HUB_DEV_RELEASES,
      messageId: releaseNote.messageId,
      emoji: "❤",
      present: true,
    });
    const reacted = (await allMessages(HUB_DEV, HUB_DEV_RELEASES)).find(
      (message) => message.messageId === releaseNote.messageId,
    );
    expect(reacted?.reactions).toEqual([{ emoji: "❤", count: 1, reactedByMe: true }]);
  });

  it("pins and unpins a message, keeping pinnedCount and scoped_pinned_messages in step", async () => {
    const { backend } = installScenario("default");
    const sent = await scopedSendMessage(TOKYO, TOKYO_GENERAL, "pin me");
    const pinnedCount = async () =>
      (await scopedSpaceChannels(TOKYO)).channels.find(
        (channel) => channel.channelId === TOKYO_GENERAL,
      )?.pinnedCount;
    expect(await pinnedCount()).toBe(2);

    await backend.invoke("scoped_pin_message", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
      messageId: sent.messageId,
    });
    expect(await pinnedCount()).toBe(3);
    const { messages: pinned } = (await backend.invoke("scoped_pinned_messages", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
    })) as { messages: Array<{ messageId: string; pinned: boolean }> };
    expect(pinned[0]?.messageId).toBe(sent.messageId);
    expect(pinned.every((message) => message.pinned)).toBe(true);

    await backend.invoke("scoped_unpin_message", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
      messageId: sent.messageId,
    });
    expect(await pinnedCount()).toBe(2);
  });

  it("clears a deleted message's reactions and pinned flag", async () => {
    const { backend } = installScenario("default");
    const sent = await scopedSendMessage(TOKYO, TOKYO_GENERAL, "temporary");
    await backend.invoke("scoped_set_reaction", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
      messageId: sent.messageId,
      emoji: "❤",
      present: true,
    });
    await backend.invoke("scoped_pin_message", {
      spaceId: TOKYO,
      channelId: TOKYO_GENERAL,
      messageId: sent.messageId,
    });
    await scopedDeleteMessage(TOKYO, TOKYO_GENERAL, sent.operationId);
    const deleted = (await allMessages(TOKYO, TOKYO_GENERAL)).find(
      (message) => message.messageId === sent.messageId,
    );
    expect(deleted?.reactions).toEqual([]);
    expect(deleted?.pinned).toBe(false);
  });
});

describe("preview scoped backend presence and typing", () => {
  it("answers presence for every member, with a link only for a connected voice peer", async () => {
    const { backend } = installScenario("voice-connected");
    const { members, sharing } = (await backend.invoke("scoped_space_presence", {
      spaceId: TOKYO,
    })) as {
      members: Array<{
        accountId: string;
        online: boolean;
        lastSeenMs: number | null;
        link: { path: "direct" | "relayed"; rttMs: number | null } | null;
      }>;
      sharing: boolean;
    };
    expect(sharing).toBe(true);
    expect(members.find((member) => member.accountId === LOCAL)).toEqual({
      accountId: LOCAL,
      online: true,
      lastSeenMs: null,
      link: null,
    });
    const aiko = members.find((member) => member.accountId === previewIds.account("aiko"));
    expect(aiko?.online).toBe(true);
    expect(aiko?.link).toEqual({ path: "direct", rttMs: expect.any(Number) });
    const sofia = members.find((member) => member.accountId === previewIds.account("sofia"));
    expect(sofia?.link).toEqual({ path: "relayed", rttMs: null });
    for (const member of members) {
      expect(member.online ? member.lastSeenMs === null : typeof member.lastSeenMs === "number").toBe(
        true,
      );
      if (!member.online) expect(member.link).toBeNull();
    }
  });

  it("answers only a voice channel's people when asked for that channel", async () => {
    const { backend } = installScenario("voice-connected");
    type Presence = { members: Array<{ accountId: string }> };
    const ask = async (args: Record<string, string>) =>
      (await backend.invoke("scoped_space_presence", args)) as Presence;
    const all = await ask({ spaceId: TOKYO });
    const call = await ask({ spaceId: TOKYO, channelId: TOKYO_LOUNGE });
    const { participants } = await scopedVoiceParticipants(TOKYO, TOKYO_LOUNGE);
    const people = [...new Set(participants.map((participant) => participant.accountId))];
    expect(call.members.map((member) => member.accountId).sort()).toEqual(people.sort());
    expect(call.members.length).toBeGreaterThan(1);
    expect(call.members.length).toBeLessThan(all.members.length);
  });

  it("shows no live session before this device's own voice join, then one once it links up", async () => {
    const { backend, runScheduled } = installScenario("default");
    type Presence = { members: Array<{ accountId: string; link: { path: string } | null }> };
    let presence = (await backend.invoke("scoped_space_presence", { spaceId: TOKYO })) as Presence;
    expect(presence.members.every((member) => member.link === null)).toBe(true);

    await scopedVoiceJoin(TOKYO, TOKYO_LOUNGE);
    presence = (await backend.invoke("scoped_space_presence", { spaceId: TOKYO })) as Presence;
    expect(
      presence.members.find((member) => member.accountId === previewIds.account("aiko"))?.link,
    ).toBeNull();

    runScheduled();
    presence = (await backend.invoke("scoped_space_presence", { spaceId: TOKYO })) as Presence;
    expect(
      presence.members.find((member) => member.accountId === previewIds.account("aiko"))?.link?.path,
    ).toBe("direct");
  });

  it("gets and sets the per-device presence settings, reflected in sharing", async () => {
    const { backend } = installScenario("default");
    expect(await backend.invoke("get_presence_settings")).toEqual({
      shareStatus: true,
      typingIndicators: true,
    });
    await backend.invoke("set_presence_settings", { shareStatus: false, typingIndicators: false });
    expect(await backend.invoke("get_presence_settings")).toEqual({
      shareStatus: false,
      typingIndicators: false,
    });
    const { sharing } = (await backend.invoke("scoped_space_presence", { spaceId: TOKYO })) as {
      sharing: boolean;
    };
    expect(sharing).toBe(false);
    await expect(
      backend.invoke("set_presence_settings", { shareStatus: "nope", typingIndicators: true }),
    ).rejects.toEqual({ code: "scoped_invalid_input" });
  });

  it("sets typing only from a writable text channel", async () => {
    const { backend } = installScenario("default");
    await expect(
      backend.invoke("scoped_set_typing", { spaceId: TOKYO, channelId: TOKYO_GENERAL, typing: true }),
    ).resolves.toBeNull();
    await expect(
      backend.invoke("scoped_set_typing", { spaceId: HUB_DEV, channelId: HUB_DEV_RELEASES, typing: true }),
    ).rejects.toEqual({ code: "scoped_rejected" });
    await expect(
      backend.invoke("scoped_set_typing", { spaceId: TOKYO, channelId: TOKYO_LOUNGE, typing: true }),
    ).rejects.toEqual({ code: "scoped_rejected" });
    await expect(
      backend.invoke("scoped_set_typing", { spaceId: TOKYO, channelId: TOKYO_GENERAL, typing: "yes" }),
    ).rejects.toEqual({ code: "scoped_invalid_input" });
  });

  it("scripts each mockup's own typist (night, lens, horizon, relay) and stays silent everywhere else", async () => {
    const worlds: readonly {
      scenario: PreviewScenarioName;
      spaceKey: string;
      channelKey: string;
      typistKey: string;
    }[] = [
      { scenario: "mockup-night", spaceKey: "night-tokyo", channelKey: "general", typistKey: "night-deniz-8" },
      { scenario: "mockup-lens", spaceKey: "lens-tokyo", channelKey: "trip-planning", typistKey: "lens-mei" },
      { scenario: "mockup-horizon", spaceKey: "horizon-tokyo", channelKey: "general", typistKey: "horizon-deniz" },
      { scenario: "mockup-relay", spaceKey: "relay-tky", channelKey: "general", typistKey: "relay-deniz" },
    ];
    for (const world of worlds) {
      const installed = installScenario(world.scenario);
      for (let frame = 0; frame < 7; frame += 1) installed.backend.tick();
      const typingEvents = installed.emitted.filter((entry) => entry.event === "scoped-typing-changed");
      expect(typingEvents).toHaveLength(2);
      expect(typingEvents[0]?.payload).toEqual({
        spaceId: previewIds.space(world.spaceKey),
        channelId: previewIds.channel(world.spaceKey, world.channelKey),
        accountIds: [previewIds.account(world.typistKey)],
      });
      expect(typingEvents[1]?.payload).toEqual({
        spaceId: previewIds.space(world.spaceKey),
        channelId: previewIds.channel(world.spaceKey, world.channelKey),
        accountIds: [],
      });
    }

    // Sky and pixel show no typing indicator in their own #chat frame.
    const quietScenarios: readonly PreviewScenarioName[] = ["default", "mockup-sky", "mockup-pixel"];
    for (const scenario of quietScenarios) {
      const quiet = installScenario(scenario);
      for (let frame = 0; frame < 20; frame += 1) quiet.backend.tick();
      expect(quiet.emitted.filter((entry) => entry.event === "scoped-typing-changed")).toEqual([]);
    }
  });
});

describe("mockup-night's voiceIdle moment (P5/Night visual review)", () => {
  const nightTokyo = previewIds.space("night-tokyo");
  const nightLounge = previewIds.channel("night-tokyo", "lounge");

  it("keeps the local device out of voice and shows the #chat moment's own riders", async () => {
    installScenario("mockup-night", { voiceIdle: true });
    const { participants } = await scopedVoiceParticipants(nightTokyo, nightLounge);
    expect(participants.map((participant) => participant.accountId)).toEqual([
      previewIds.account("night-mira-27"),
      previewIds.account("night-kenji-8"),
      previewIds.account("night-selin-10"),
    ]);
    expect(participants.some((participant) => participant.isLocal)).toBe(false);
    expect((await scopedVoiceState()).channel).toBeNull();
  });

  it("keeps the usual connected roster and the local device without voiceIdle", async () => {
    installScenario("mockup-night");
    const { participants } = await scopedVoiceParticipants(nightTokyo, nightLounge);
    const accountIds = participants.map((participant) => participant.accountId);
    expect(accountIds).toContain(previewIds.account("night-mira-27"));
    expect(accountIds).not.toContain(previewIds.account("night-kenji-8"));
    expect(accountIds).not.toContain(previewIds.account("night-selin-10"));
    expect(participants.some((participant) => participant.isLocal)).toBe(true);
    expect((await scopedVoiceState()).channel).not.toBeNull();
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
      joinId: expect.stringMatching(/^[a-f0-9]{32}$/), video: false, canShare: true,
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
    await expect(scopedVoiceJoin(TOKYO, TOKYO_LOUNGE)).rejects.toEqual({
      code: "scoped_network_unavailable",
    });
    expect(await getMailboxSettings()).toMatchObject({
      operatorAvailable: true,
      deliveryHealth: "unavailable",
      unavailableStores: [],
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
    expect((await scopedSpaceMembersPage(large.spaceId, null, 500)).members).toHaveLength(500);
    expect(await allMessages(large.spaceId, previewIds.channel("crowd-large-space", "general"))).toHaveLength(
      600,
    );
  });

  it("lists Spaces still being fetched only in the syncing-space scenario, and retries and removes them", async () => {
    // A frozen clock: the retry stamps `Date.now()`, and a full run can cross a millisecond
    // between the retry and the check.
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date("2026-11-06T12:00:00Z"));
    try {
      await syncingSpacesScenario();
    } finally {
      vi.useRealTimers();
    }
  });

  async function syncingSpacesScenario() {
    const plain = installScenario("default");
    expect(((await plain.backend.invoke("scoped_list_spaces")) as { syncing: unknown[] }).syncing).toEqual([]);

    const { backend } = installScenario("syncing-space");
    const list = async () => ((await backend.invoke("scoped_list_spaces")) as {
      syncing: Array<{ spaceId: string; name: string | null; state: string; lastAttemptMs: number | null }>;
    }).syncing;
    const syncing = await list();
    expect(syncing.map((row) => [row.name, row.state])).toEqual([
      [null, "connecting"], ["Old Crew", "noPeerReachable"], ["Film Archive", "unreachable"],
    ]);
    await backend.invoke("scoped_retry_syncing_space", { spaceId: syncing[2].spaceId });
    expect((await list())[2].lastAttemptMs).toBe(Date.now());
    await backend.invoke("scoped_remove_syncing_space", { spaceId: syncing[1].spaceId });
    expect((await list()).map((row) => row.name)).toEqual([null, "Film Archive"]);
    expect(buildPreviewWorld("syncing-space").defaultRoute).toBe("/spaces");
  }

  it("resolves a catalogue id to its world and route, and a bare world name to itself", () => {
    const entry = resolveCatalogueScenario("spaces-text");
    expect(entry.world).toBe("default");
    expect(entry.route).toContain("/spaces/");
    expect(resolveCatalogueScenario("offline")).toEqual({ id: "offline", world: "offline" });
    expect(resolveCatalogueScenario("not-a-real-id")).toEqual({ id: "default", world: "default" });
  });
});

describe("preview mockup experiences", () => {
  // The Space key each experience's own mockup draws with the Tokyo/Istanbul
  // artwork (fixtures/mockups.mjs's own per-experience citation comments);
  // relay names them "tky"/"ist" rather than "tokyo"/"istanbul".
  const TOKYO_ISTANBUL_KEYS: Record<string, readonly [string, string]> = {
    sky: ["sky-tokyo", "sky-istanbul"],
    night: ["night-tokyo", "night-istanbul"],
    lens: ["lens-tokyo", "lens-istanbul"],
    horizon: ["horizon-tokyo", "horizon-istanbul"],
    pixel: ["pixel-tokyo", "pixel-istanbul"],
    relay: ["relay-tky", "relay-ist"],
  };

  const MOCKUP_WORLDS: readonly PreviewScenarioName[] = [
    "mockup-sky",
    "mockup-night",
    "mockup-lens",
    "mockup-horizon",
    "mockup-pixel",
    "mockup-relay",
  ];

  it("keys every experience's switcherOrder to exactly its own Spaces, and its places to exactly the Tokyo/Istanbul artwork", () => {
    expect([...MOCKUP_EXPERIENCE_KEYS].sort())
      .toEqual([...Object.keys(TOKYO_ISTANBUL_KEYS), "terminal"].sort());
    for (const expKey of MOCKUP_EXPERIENCE_KEYS) {
      const experience = MOCKUP_EXPERIENCES[expKey];
      if (experience === undefined) throw new Error(`no experience for ${expKey}`);
      const spaceKeys = (experience.spaces as ReadonlyArray<{ key: string }>).map((space) => space.key);
      expect([...experience.switcherOrder].sort()).toEqual([...spaceKeys].sort());
      if (expKey === "terminal") {
        expect(experience.places).toEqual(Object.fromEntries(spaceKeys.map(key => [key, null])));
        continue;
      }
      const keys = TOKYO_ISTANBUL_KEYS[expKey];
      if (keys === undefined) throw new Error(`no Tokyo/Istanbul keys for ${expKey}`);
      const [tokyoKey, istanbulKey] = keys;
      // Istanbul is the experience's own Istanbul; Aperture and Horizon have no cities of their own.
      const set = expKey === "lens" || expKey === "horizon" ? "sky" : expKey;
      expect(experience.places).toEqual({
        [tokyoKey]: null,
        [istanbulKey]: { kind: "catalog", id: `${set}-istanbul` },
      });
    }
  });

  it("seeds no devices for a mockup world, unlike a normal ready scenario", () => {
    for (const world of MOCKUP_WORLDS) {
      const account = buildPreviewWorld(world).snapshot.account;
      expect(account.state === "ready" ? account.devices.items : null).toEqual([]);
    }
    const defaultAccount = buildPreviewWorld("default").snapshot.account;
    expect(defaultAccount.state === "ready" ? defaultAccount.devices.items.length : 0).toBeGreaterThan(
      0,
    );
  });

  it("gives night's Yappers Dev and Film Club an unread switcher dot, like the mockup's own `unread: true` (P5/Night visual review)", async () => {
    installScenario("mockup-night");
    const hubDev = await scopedSpaceChannels(previewIds.space("night-hubdev-14"));
    const filmClub = await scopedSpaceChannels(previewIds.space("night-film-2"));
    expect(hubDev.channels.some((channel) => channel.unreadCount > 0)).toBe(true);
    expect(filmClub.channels.some((channel) => channel.unreadCount > 0)).toBe(true);
    // Istanbul is not one of the two the review named; unaffected.
    const istanbul = await scopedSpaceChannels(previewIds.space("night-istanbul"));
    expect(istanbul.channels.every((channel) => channel.unreadCount === 0)).toBe(true);
  });

  it("matches each chat concept's local call membership and remote roster", async () => {
    for (const expKey of MOCKUP_EXPERIENCE_KEYS) {
      const experience = MOCKUP_EXPERIENCES[expKey];
      if (experience === undefined) throw new Error(`no experience for ${expKey}`);
      const entry = resolveCatalogueScenario(`mockup-${expKey}-chat`);
      expect(entry.voiceIdle).toBe(experience.voiceIdle ?? true);
      installScenario(entry.world, { voiceIdle: entry.voiceIdle });
      const activeSpaceId = previewIds.space(experience.activeSpaceKey);
      const voiceChannelId = previewIds.channel(experience.activeSpaceKey, experience.voiceChannelKey);
      const { participants } = await scopedVoiceParticipants(activeSpaceId, voiceChannelId);
      expect(participants.length).toBeGreaterThan(0);
      expect(participants.some((participant) => participant.isLocal)).toBe(!entry.voiceIdle);
      expect((await scopedVoiceState()).channel?.spaceId ?? null)
        .toBe(entry.voiceIdle ? null : activeSpaceId);
      if (experience.idleVoiceRoster !== undefined) {
        expect(participants.filter(participant => !participant.isLocal)
          .map((participant) => participant.accountId)).toEqual(
          experience.idleVoiceRoster.map(([personKey]) => previewIds.account(personKey)),
        );
      }
    }
  });
});

describe("night's own line colours (P5/Night visual review)", () => {
  // design-system 4.2 / the mockup's own SPACES: Hub Dev violet, Night Owls
  // pink, Film Club lime -- `lineColor` (shared/experiences/night/palettes)
  // hashes the *derived* spaceId, not the fixture key, so this is a
  // regression check on the specific keys `fixtures/mockups.mjs` search-picked
  // to land there, not a fact about `lineColor` itself.
  it("lands Yappers Dev, Night Owls and Film Club on their own mockup line colour", () => {
    expect(lineColor(previewIds.space("night-hubdev-14"))).toBe("#AFA3FF");
    expect(lineColor(previewIds.space("night-owls-3"))).toBe("#FF8FB8");
    expect(lineColor(previewIds.space("night-film-2"))).toBe("#B6EE7E");
  });
});

describe("night's own person colours (batch A round, item 1)", () => {
  // `personOf` (shared/experiences/night/palettes) is now the unsalted
  // `NIGHT_PEOPLE[fnv1a32(accountId) % 10]`, so landing a specific mockup
  // person on their own gradient means the fixture key search-picked --
  // this is a regression check on those exact keys, not a fact about
  // `personOf` itself. The shared LOCAL account (arda) cannot be recoloured
  // per world and is not checked here.
  it("lands each renamed Night person on their own mockup gradient", () => {
    const gradientOf = (personKey: string) => {
      const person = personOf(previewIds.account(personKey));
      return { a: person.a, b: person.b };
    };
    expect(gradientOf("night-kenji-8")).toEqual({ a: "#0b4660", b: "#27b5d8" });
    expect(gradientOf("night-mira-27")).toEqual({ a: "#541640", b: "#d64f8a" });
    expect(gradientOf("night-deniz-8")).toEqual({ a: "#5e250c", b: "#e07a32" });
    expect(gradientOf("night-lucas-2")).toEqual({ a: "#1b421a", b: "#5fae41" });
    expect(gradientOf("night-selin-10")).toEqual({ a: "#2a1f5e", b: "#7f6cf0" });
    expect(gradientOf("night-yuki-15")).toEqual({ a: "#3a2440", b: "#9a5a8c" });
    expect(gradientOf("night-tomas-5")).toEqual({ a: "#403018", b: "#b08a3c" });
    expect(gradientOf("night-ayse-2")).toEqual({ a: "#1a3a3a", b: "#3fa39a" });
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
      history_unavailable: false, bootstrap_pending: false,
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

  it("steps a sent packet's own activity entry to \"received\", not \"sent\" (P6-C-5: not receipt evidence)", async () => {
    const scheduled: (() => void)[] = [];
    const published: ActivityItemSnapshot[][] = [];
    const host: PreviewHost = {
      emit: () => {},
      revision: () => 12,
      accountId: () => LOCAL,
      deviceId: () => previewIds.localDeviceId,
      schedule: (callback) => {
        scheduled.push(callback);
      },
    };
    const mock: DirectMessageDeliveryMock = {
      setActivity: (items) => {
        published.push([...items]);
      },
      emitStateChanged: () => {},
    };
    const backend = createDirectMessageBackend(buildPreviewWorld("default"), host, mock);
    const aiko = previewIds.account("aiko");
    await backend.invoke("send_packet", {
      peerAccountId: aiko,
      contentType: "text/plain; charset=utf-8",
      payload: Array.from(new TextEncoder().encode("On my way")),
    });
    const sentEntry = () => published.at(-1)?.find((item) => item.peerAccountId === aiko);
    expect(sentEntry()?.state).toBe("pending");
    for (const callback of scheduled.splice(0)) callback();
    expect(sentEntry()?.state).toBe("received");
  });
});

describe("preview threads", () => {
  it("tells a followed thread's reader with a spaceThread scope, and answers one thread's summary and read position", async () => {
    const { backend, emitted } = installScenario("default");
    const ids = { spaceId: TOKYO, channelId: TOKYO_GENERAL };
    const anchor = await scopedSendMessage(TOKYO, TOKYO_GENERAL, "plan the trip");
    await backend.invoke("scoped_create_thread", { ...ids, anchor: anchor.operationId, title: "Trip plans" });
    const kenji = previewIds.account("kenji");
    emitted.length = 0;
    await backend.invoke("preview_receive_thread_message", { ...ids, thread: anchor.operationId, authorAccountId: kenji, text: "booked" });
    const scopes = emitted.flatMap((entry) => ((entry.payload as { scopes?: { kind: string }[] }).scopes ?? []));
    expect(scopes).toContainEqual({ kind: "spaceThread", spaceId: TOKYO, channelId: TOKYO_GENERAL, thread: anchor.operationId });
    emitted.length = 0;
    await backend.invoke("scoped_set_thread_following", { spaceId: TOKYO, anchor: anchor.operationId, following: false });
    await backend.invoke("preview_receive_thread_message", { ...ids, thread: anchor.operationId, authorAccountId: kenji, text: "plain" });
    await backend.invoke("preview_receive_thread_message", { ...ids, thread: anchor.operationId, authorAccountId: kenji, text: "@you", mention: true });
    const later = emitted.flatMap((entry) => ((entry.payload as { scopes?: { kind: string; mention?: true }[] }).scopes ?? [])).filter((scope) => scope.kind === "spaceThread");
    expect(later).toEqual([expect.objectContaining({ mention: true })]);

    const before = (await backend.invoke("scoped_thread_summary", { ...ids, anchor: anchor.operationId })) as { lastMessage: { preview: string }; unread: number; readAtMs: number | null };
    expect(before.lastMessage.preview).toBe("@you");
    expect(before.unread).toBeGreaterThan(0);
    await backend.invoke("scoped_mark_thread_read", { ...ids, anchor: anchor.operationId });
    const after = (await backend.invoke("scoped_thread_summary", { ...ids, anchor: anchor.operationId })) as { unread: number; readAtMs: number | null };
    expect(after.unread).toBe(0);
    expect(after.readAtMs).not.toBeNull();
    expect(await backend.invoke("scoped_thread_summary", { ...ids, anchor: "f".repeat(64) })).toBeNull();
  });
  it("makes a thread on a message, lists it, pages and sends into it, and keeps its messages out of the timeline", async () => {
    const { backend } = installScenario("default");
    const anchor = await scopedSendMessage(TOKYO, TOKYO_GENERAL, "plan the trip");
    const ids = { spaceId: TOKYO, channelId: TOKYO_GENERAL };
    const created = (await backend.invoke("scoped_create_thread", {
      ...ids, anchor: anchor.operationId, title: "Trip plans",
    })) as { operationId: string };
    await backend.invoke("scoped_send_message", {
      ...ids, text: "day one", replyTo: null, thread: anchor.operationId,
    });

    const threads = (await backend.invoke("scoped_channel_threads", ids)) as { threadId: string; anchor: string; replyCount: number; title: string }[];
    expect(threads).toEqual([expect.objectContaining({ threadId: created.operationId, anchor: anchor.operationId, replyCount: 1, title: "Trip plans" })]);

    const page = (await backend.invoke("scoped_thread_messages", { ...ids, anchor: anchor.operationId, before: null, limit: 10 })) as { messages: { threadId?: string }[] };
    expect(page.messages.map((message) => message.threadId)).toEqual([anchor.operationId]);

    const main = (await backend.invoke("scoped_channel_messages", { ...ids, before: null, limit: 200 })) as { messages: { createOperationId: string; threadId?: string; thread?: { replyCount: number } }[] };
    expect(main.messages.some((message) => message.threadId !== undefined)).toBe(false);
    expect(main.messages.find((message) => message.createOperationId === anchor.operationId)?.thread?.replyCount).toBe(1);

    await backend.invoke("scoped_update_thread", { ...ids, threadId: created.operationId, update: { archived: true } });
    await expect(backend.invoke("scoped_send_message", { ...ids, text: "late", replyTo: null, thread: anchor.operationId })).rejects.toMatchObject({ code: "scoped_rejected" });
  });

  it("starts a standalone thread whose first message stays in the timeline, and a forum's tags", async () => {
    const { backend } = installScenario("default");
    const ids = { spaceId: TOKYO, channelId: TOKYO_GENERAL };
    const started = (await backend.invoke("scoped_start_thread", { ...ids, title: "Ideas", text: "first", tags: [] })) as { anchor: string };
    const main = (await backend.invoke("scoped_channel_messages", { ...ids, before: null, limit: 200 })) as { messages: { createOperationId: string; threadId?: string; thread?: unknown }[] };
    const first = main.messages.find((message) => message.createOperationId === started.anchor);
    expect(first?.threadId).toBe(started.anchor);
    expect(first?.thread).toBeDefined();

    await backend.invoke("scoped_set_forum_tags", { ...ids, tags: { tags: [{ id: 1, name: "Bug", emoji: null }], requireTag: true } });
    expect(await backend.invoke("scoped_forum_tags", ids)).toEqual({ tags: [{ id: 1, name: "Bug", emoji: null }], requireTag: true });
  });
});
