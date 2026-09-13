import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  acceptContact,
  acceptSpaceApprovalJoinRequest,
  acceptSpaceInvite,
  approveSpaceJoinRequest,
  applySpaceMessageAction,
  archiveSpaceChannel,
  blockContact,
  archiveSpaceCategory,
  assignSpaceChannelCategory,
  changeSpaceGovernance,
  clearConversationHistory,
  commandErrorCode,
  commandErrorDiagnostic,
  createAccount,
  createSpace,
  createSpaceCategory,
  createSpaceChannel,
  createApprovalSpaceLink,
  discardSpaceAttachmentSelection,
  denySpaceApprovalJoinRequest,
  exportSpaceAttachment,
  exportOpenSpaceLink,
  fetchSpaceAttachment,
  getConversationPage,
  getIncomingSpaceInvitesPage,
  getOutgoingSpaceInvitesPage,
  getSpaceAttachmentState,
  getSpaceApprovalJoinRequests,
  getSpaceDetail,
  getSpaceFreshnessDiagnostic,
  getSpaceJoinRequests,
  getSpaceMembers,
  getSpaceMessages,
  getSpacesPage,
  ignoreContact,
  inviteSpaceMember,
  joinSpaceLink,
  markConversationRead,
  markSpaceChannelRead,
  parseSpaceChannelMutationResponse,
  parseSpaceApprovalJoinRequestsPageResponse,
  pickSpaceAttachments,
  parseSpaceDetailResponse,
  parseSpaceFreshnessDiagnosticResponse,
  parseSpacesPageResponse,
  removeSpaceAvatar,
  removeSpaceAttachmentSelectionFile,
  retrySpaceFreshness,
  parseRetrySpaceFreshnessResponse,
  resumeSpaceApprovalJoin,
  revokeSpaceInvite,
  revokeApprovalSpaceLink,
  rotateApprovalSpaceLink,
  resumeAccountBackup,
  resumeDevicePairing,
  cancelDevicePairing,
  searchSpaceMessages,
  sendSpaceMessage,
  setSpaceAvatar,
  updateSpaceChannel,
  updateSpaceCategory,
  type AccountBackupResponse,
  type AcceptSpaceInviteResponse,
  type ApproveSpaceJoinRequestResponse,
  type ContactSnapshot,
  type ConversationPageResponse,
  type CreateSpaceResponse,
  type ExportSpaceAttachmentResponse,
  type FetchSpaceAttachmentResponse,
  type IncomingSpaceInvitesPageResponse,
  type OutgoingSpaceInvitesPageResponse,
  type SpaceAttachmentStateResponse,
  type SpaceApprovalJoinRequestMutationResponse,
  type SpaceApprovalJoinRequestsPageResponse,
  type SpaceDetailResponse,
  type SpaceCategoryMutationResponse,
  type SpaceAvatarMutationResponse,
  type SpaceGovernanceChange,
  type SpaceGovernanceMutationResponse,
  type SpaceChannelMutationResponse,
  type SpaceJoinRequestsPageResponse,
  type SpaceMembersPageResponse,
  type SpaceMessagesPageResponse,
  type SpaceMessageSearchPageResponse,
  type SpacesPageResponse,
  type SendSpaceMessageResponse,
  type SpaceMessageAction,
  type SpaceMessageActionResponse,
  type MarkSpaceChannelReadResponse,
} from "./backend";

it("targets pairing resume and discard at the captured persistent session", async () => {
  vi.mocked(invoke).mockResolvedValue({});
  await resumeDevicePairing("session-a");
  expect(invoke).toHaveBeenLastCalledWith("resume_device_pairing", { sessionId: "session-a" });
  await cancelDevicePairing("session-b");
  expect(invoke).toHaveBeenLastCalledWith("cancel_device_pairing", { sessionId: "session-b" });
});

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const response: AccountBackupResponse = {
  snapshot: {
    revision: 7,
    backend: {
      storeOpen: true,
      schemaVersion: 1,
      supportedSchemaVersion: 1,
      contentStorageDegraded: false,
      network: { state: "waiting_for_account" },
      mailbox: { state: "ready" },
    },
    account: {
      state: "ready",
      accountId: "account-id",
      deviceId: "device-id",
      deviceGeneration: 1,
      profile: null,
      friendInvite: null,
      contacts: [],
      devices: { manifestId: "manifest-id", items: [] },
      isAdmin: true,
      backupPending: true,
    },
  },
  verificationPositions: [0, 4, 8],
  backupWords: "placeholder words stay inside mocked response",
};

describe("account backup bridge contract", () => {
  beforeEach(() => {
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockResolvedValue(response);
  });

  it.each([
    ["create_account", createAccount],
    ["resume_account_backup", resumeAccountBackup],
  ] as const)(
    "preserves backend verification positions for %s",
    async (command, call) => {
      const result = await call();

      expect(invoke).toHaveBeenCalledWith(command);
      expect(result.verificationPositions).toEqual([0, 4, 8]);
    },
  );
});

describe("Space freshness bridge contract", () => {
  const spaceId = "7".repeat(64);

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("accepts exact diagnostic and retry outcomes", async () => {
    const diagnostic = {
      spaceId,
      lifecycle: "locally_verified_stale",
      retry: "available",
    } as const;
    const retry = { spaceId, outcome: "scheduled" } as const;

    expect(parseSpaceFreshnessDiagnosticResponse(diagnostic)).toEqual(diagnostic);
    expect(parseRetrySpaceFreshnessResponse(retry)).toEqual(retry);

    vi.mocked(invoke).mockResolvedValue(diagnostic);
    await expect(getSpaceFreshnessDiagnostic(spaceId)).resolves.toEqual(diagnostic);
    expect(invoke).toHaveBeenLastCalledWith("get_space_freshness_diagnostic", {
      spaceId,
    });

    vi.mocked(invoke).mockResolvedValue(retry);
    await expect(retrySpaceFreshness(spaceId)).resolves.toEqual(retry);
    expect(invoke).toHaveBeenLastCalledWith("retry_space_freshness", { spaceId });
  });

  it.each([
    ["diagnostic extra field", { spaceId, lifecycle: "current", retry: "not_needed", endpoint: "leak" }],
    ["diagnostic invalid lifecycle", { spaceId, lifecycle: "route_ready", retry: "available" }],
    ["diagnostic invalid retry", { spaceId, lifecycle: "current", retry: "automatic" }],
  ])("rejects hostile %s", (_label, value) => {
    expect(() => parseSpaceFreshnessDiagnosticResponse(value)).toThrow(/invalid/u);
  });

  it.each([
    ["retry extra field", { spaceId, outcome: "scheduled", route: "leak" }],
    ["retry invalid outcome", { spaceId, outcome: "queued" }],
    [
      "retry inherited required field",
      Object.assign(Object.create({ outcome: "scheduled" }), { spaceId, extra: true }),
    ],
  ])("rejects hostile %s response", (_label, value) => {
    expect(() => parseRetrySpaceFreshnessResponse(value)).toThrow(/invalid/u);
  });
});

describe("approval-required Space join request boundary", () => {
  const spaceId = "a".repeat(64);
  const accountId = "b".repeat(64);
  const requestDigest = "c".repeat(64);
  const requesterAccountId = "d".repeat(64);
  const cursor = `0108${"e".repeat(288)}`;
  const page = {
    revision: "18446744073709551615",
    accountId,
    spaceId,
    spaceRevision: "9007199254740993",
    pendingCount: "1",
    intakeEpoch: "18446744073709551614",
    records: [
      {
        requestDigest,
        requesterAccountId,
        requestedAtMs: "9007199254740994",
        expiresAtMs: "9007199254741994",
        allowedActions: ["accept", "deny"],
      },
    ],
    nextCursor: cursor,
  } satisfies SpaceApprovalJoinRequestsPageResponse;
  const accepted = {
    spaceId,
    requestDigest,
    action: "accept",
    roomRevision: "9007199254740994",
    write: "inserted",
  } satisfies SpaceApprovalJoinRequestMutationResponse;
  const denied = {
    spaceId,
    requestDigest,
    action: "deny",
    roomRevision: "9007199254740993",
    write: "denied",
  } satisfies SpaceApprovalJoinRequestMutationResponse;

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("accepts the bounded safe projection and exact query envelope", async () => {
    vi.mocked(invoke).mockResolvedValue(page);

    await expect(getSpaceApprovalJoinRequests(spaceId, cursor, 100)).resolves.toEqual(
      page,
    );
    expect(invoke).toHaveBeenCalledWith("get_space_approval_join_requests", {
      spaceId,
      cursor,
      limit: 100,
    });
    expect(page.pendingCount).toBe("1");
    expect(page.intakeEpoch).toBe("18446744073709551614");
    expect("projectionDigest" in page).toBe(false);
    expect("proof" in page.records[0]!).toBe(false);
  });

  it("binds accept and deny responses to immutable request scope", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(accepted).mockResolvedValueOnce(denied);

    await expect(
      acceptSpaceApprovalJoinRequest(spaceId, requestDigest, "9007199254740993"),
    ).resolves.toEqual(accepted);
    expect(invoke).toHaveBeenNthCalledWith(1, "accept_space_approval_join_request", {
      spaceId,
      requestDigest,
      expectedRoomRevision: "9007199254740993",
    });
    await expect(
      denySpaceApprovalJoinRequest(spaceId, requestDigest, "9007199254740993"),
    ).resolves.toEqual(denied);
    expect(invoke).toHaveBeenNthCalledWith(2, "deny_space_approval_join_request", {
      spaceId,
      requestDigest,
      expectedRoomRevision: "9007199254740993",
    });
  });

  it.each([
    ["extra page key", (value: any) => (value.bearer = "secret")],
    ["noncanonical count", (value: any) => (value.pendingCount = "01")],
    ["oversize count", (value: any) => (value.pendingCount = "1025")],
    ["count below records", (value: any) => (value.pendingCount = "0")],
    ["bad digest", (value: any) => (value.records[0].requestDigest = "digest")],
    ["zero requester", (value: any) => (value.records[0].requesterAccountId = "0".repeat(64))],
    ["reversed time", (value: any) => (value.records[0].expiresAtMs = value.records[0].requestedAtMs)],
    ["partial actions", (value: any) => (value.records[0].allowedActions = ["accept"])],
    ["reversed actions", (value: any) => value.records[0].allowedActions.reverse()],
    ["projection leak", (value: any) => (value.records[0].projectionDigest = "e".repeat(64))],
    ["noncanonical cursor", (value: any) => (value.nextCursor = cursor.toUpperCase())],
  ])("rejects hostile approval page: %s", (_label, mutate) => {
    const hostile = structuredClone(page);
    mutate(hostile);
    expect(() => parseSpaceApprovalJoinRequestsPageResponse(hostile, spaceId)).toThrow(
      /invalid/u,
    );
  });

  it.each([
    ["wrong space", { ...accepted, spaceId: "e".repeat(64) }],
    ["wrong digest", { ...accepted, requestDigest: "e".repeat(64) }],
    ["wrong action", { ...accepted, action: "deny" }],
    ["wrong write family", { ...accepted, write: "denied" }],
    ["secret field", { ...accepted, endpoint: "127.0.0.1" }],
  ])("rejects hostile mutation response: %s", async (_label, hostile) => {
    vi.mocked(invoke).mockResolvedValue(hostile);
    await expect(
      acceptSpaceApprovalJoinRequest(spaceId, requestDigest, "1"),
    ).rejects.toThrow(/invalid/u);
  });

  it("rejects invalid request envelopes before invoke", () => {
    for (const run of [
      () => getSpaceApprovalJoinRequests("space", null, 100),
      () => getSpaceApprovalJoinRequests(spaceId, "opaque", 100),
      () => getSpaceApprovalJoinRequests(spaceId, null, 101),
      () => acceptSpaceApprovalJoinRequest(spaceId, "0".repeat(64), "1"),
      () => denySpaceApprovalJoinRequest(spaceId, requestDigest, "01"),
    ]) {
      expect(run).toThrow(/invalid/u);
    }
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe("desktop bridge contact contract", () => {
  it("matches the Tauri camelCase action eligibility projection", () => {
    const contact = {
      accountId: "peer",
      state: "pending",
      requestId: "request",
      profile: null,
      canAccept: true,
      canIgnore: true,
      canBlock: true,
    } satisfies ContactSnapshot;
    expect(Object.keys(contact)).toEqual([
      "accountId",
      "state",
      "requestId",
      "profile",
      "canAccept",
      "canIgnore",
      "canBlock",
    ]);
  });

  it("uses the registered relationship commands and exact identifiers", async () => {
    vi.mocked(invoke).mockResolvedValue(response.snapshot);

    await acceptContact("request-id");
    expect(invoke).toHaveBeenLastCalledWith("accept_contact", {
      requestId: "request-id",
    });
    await ignoreContact("peer-id", "request-id");
    expect(invoke).toHaveBeenLastCalledWith("ignore_contact", {
      peerAccountId: "peer-id",
      requestId: "request-id",
    });
    await blockContact("peer-id");
    expect(invoke).toHaveBeenLastCalledWith("block_contact", {
      peerAccountId: "peer-id",
    });
  });
});

describe("conversation history bridge contract", () => {
  const conversationPage = {
    revision: 12,
    messages: [
      {
        direction: "incoming",
        peerAccountId: "peer-id",
        deliveryId: "delivery-id",
        packetId: "packet-id",
        createdAtMs: 100,
        admittedAtMs: 101,
        archiveSeq: "18446744073709551614",
        text: "hello",
      },
    ],
    nextBeforeSeq: "9007199254740993",
    readThroughSeq: "9007199254740992",
  } satisfies ConversationPageResponse;

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  const aboveSafeInteger = "18446744073709551615";
  const categoryId = "c".repeat(64);
  const detail = {
    revision: aboveSafeInteger,
    space: {
      spaceId: "a".repeat(64),
      revision: "9007199254740993",
      name: "Cave",
      avatarAsset: null,
      visibility: "unlisted",
      joinPolicy: "approval_required",
      role: "owner",
      isMember: true,
      isBanned: false,
      categories: [
        {
          categoryId,
          name: "Roadmap",
          position: 0,
          allowedActions: ["update", "archive"],
        },
      ],
      channels: [
        {
          channelId: "b".repeat(64),
          kind: "text",
          name: "general",
          topic: null,
          position: 0,
          categoryId,
          archived: false,
          allowedActions: ["update", "archive"],
          unread: { kind: "marker_only", reason: "retention_boundary" },
          mentionUnread: { kind: "exact", count: 1 },
        },
      ],
      capabilities: ["send_messages", "manage_channels"],
      messageAuthoring: {
        kind: "ready",
        expectedRoomRevision: "9007199254740993",
      },
      usability: {
        access: "locally_usable",
        freshness: "current",
        diagnostic: null,
      },
      unread: { kind: "unknown", reason: "incomplete_aggregate" },
      mentionUnread: { kind: "exact", count: 1 },
    },
  } satisfies SpaceDetailResponse;

  const invalidSpaceDetails: Array<
    [string, (value: SpaceDetailResponse) => void]
  > = [
    [
      "extra response key",
      (value) => void Object.assign(value, { extra: true }),
    ],
    [
      "missing response key",
      (value) => void delete (value as { revision?: string }).revision,
    ],
    [
      "extra Space key",
      (value) => void Object.assign(value.space, { extra: true }),
    ],
    [
      "removed runtime revision field",
      (value) => void Object.assign(value.space, { runtimeRevision: "1" }),
    ],
    [
      "extra category key",
      (value) =>
        void Object.assign(value.space.categories[0]!, { extra: true }),
    ],
    [
      "extra channel key",
      (value) => void Object.assign(value.space.channels[0]!, { extra: true }),
    ],
    [
      "extra unread key",
      (value) => void Object.assign(value.space.unread, { extra: true }),
    ],
    ["non-canonical response revision", (value) => (value.revision = "01")],
    [
      "overflow Space revision",
      (value) => (value.space.revision = "18446744073709551616"),
    ],
    ["uppercase Space id", (value) => (value.space.spaceId = "A".repeat(64))],
    [
      "zero category id",
      (value) => (value.space.categories[0]!.categoryId = "0".repeat(64)),
    ],
    ["short channel id", (value) => (value.space.channels[0]!.channelId = "b")],
    [
      "Space/category ID collision",
      (value) => (value.space.categories[0]!.categoryId = value.space.spaceId),
    ],
    [
      "duplicate combined entity id",
      (value) => (value.space.channels[0]!.channelId = categoryId),
    ],
    [
      "missing category reference",
      (value) => (value.space.channels[0]!.categoryId = "d".repeat(64)),
    ],
    [
      "too many categories",
      (value) =>
        (value.space.categories = Array.from(
          { length: 501 },
          () => value.space.categories[0]!,
        )),
    ],
    [
      "too many channels",
      (value) =>
        (value.space.channels = Array.from(
          { length: 501 },
          () => value.space.channels[0]!,
        )),
    ],
    [
      "unknown visibility",
      (value) => (value.space.visibility = "private" as never),
    ],
    [
      "unknown join policy",
      (value) => (value.space.joinPolicy = "invite" as never),
    ],
    ["unknown role", (value) => (value.space.role = "guest" as never)],
    [
      "unknown access state",
      (value) => (value.space.usability.access = "available" as never),
    ],
    [
      "unknown freshness state",
      (value) => (value.space.usability.freshness = "delayed" as never),
    ],
    [
      "unknown diagnostic lane",
      (value) => {
        value.space.usability.diagnostic = {
          lane: "transport" as never,
          failure: "background_unavailable",
        };
      },
    ],
    [
      "unknown diagnostic failure",
      (value) => {
        value.space.usability.diagnostic = {
          lane: "room_sync",
          failure: "endpoint_unreachable" as never,
        };
      },
    ],
    [
      "unknown channel kind",
      (value) => (value.space.channels[0]!.kind = "voice" as never),
    ],
    [
      "unknown capability",
      (value) => value.space.capabilities.push("unknown" as never),
    ],
    [
      "duplicate capability",
      (value) => value.space.capabilities.push("manage_channels"),
    ],
    [
      "non-canonical capability order",
      (value) => value.space.capabilities.reverse(),
    ],
    [
      "unknown message authoring state",
      (value) =>
        (value.space.messageAuthoring = { kind: "runtime_ready" } as never),
    ],
    [
      "non-canonical message authoring revision",
      (value) =>
        (value.space.messageAuthoring = {
          kind: "ready",
          expectedRoomRevision: "01",
        }),
    ],
    [
      "extra denied message authoring key",
      (value) =>
        (value.space.messageAuthoring = {
          kind: "denied",
          expectedRoomRevision: "1",
        } as never),
    ],
    [
      "unknown category action",
      (value) =>
        value.space.categories[0]!.allowedActions.push("delete" as never),
    ],
    [
      "duplicate channel action",
      (value) => value.space.channels[0]!.allowedActions.push("archive"),
    ],
    ["non-boolean membership", (value) => (value.space.isMember = 1 as never)],
    ["non-boolean ban", (value) => (value.space.isBanned = null as never)],
    [
      "generic avatar URL",
      (value) => (value.space.avatarAsset = "https://example.com/avatar.png"),
    ],
    [
      "data avatar URL",
      (value) => (value.space.avatarAsset = "data:image/png;base64,AAAA"),
    ],
    [
      "file avatar URL",
      (value) => (value.space.avatarAsset = "file:///tmp/avatar.png"),
    ],
    [
      "wrong avatar host",
      (value) =>
        (value.space.avatarAsset =
          "hub-avatar://other/v1/AAAAAAAAAAAAAAAAAAAAAA"),
    ],
    [
      "wrong avatar path",
      (value) =>
        (value.space.avatarAsset =
          "hub-avatar://localhost/v2/AAAAAAAAAAAAAAAAAAAAAA"),
    ],
    [
      "short avatar token",
      (value) =>
        (value.space.avatarAsset =
          "hub-avatar://localhost/v1/AAAAAAAAAAAAAAAAAAAAA"),
    ],
    [
      "padded avatar token",
      (value) =>
        (value.space.avatarAsset =
          "hub-avatar://localhost/v1/AAAAAAAAAAAAAAAAAAAAA="),
    ],
    [
      "noncanonical avatar token",
      (value) =>
        (value.space.avatarAsset =
          "hub-avatar://localhost/v1/AAAAAAAAAAAAAAAAAAAAAB"),
    ],
    [
      "archived detail channel",
      (value) => (value.space.channels[0]!.archived = true),
    ],
    ["empty Space name", (value) => (value.space.name = "")],
    ["oversize Space name", (value) => (value.space.name = "a".repeat(129))],
    [
      "control in category name",
      (value) => (value.space.categories[0]!.name = "bad\nname"),
    ],
    [
      "untrimmed channel name",
      (value) => (value.space.channels[0]!.name = " general"),
    ],
    [
      "oversize channel name",
      (value) => (value.space.channels[0]!.name = "é".repeat(51)),
    ],
    [
      "non-string topic",
      (value) => (value.space.channels[0]!.topic = 1 as never),
    ],
    ["untrimmed topic", (value) => (value.space.channels[0]!.topic = " topic")],
    [
      "control in topic",
      (value) => (value.space.channels[0]!.topic = "bad\u0000topic"),
    ],
    [
      "oversize topic",
      (value) => (value.space.channels[0]!.topic = "é".repeat(513)),
    ],
    [
      "negative category position",
      (value) => (value.space.categories[0]!.position = -1),
    ],
    [
      "fractional channel position",
      (value) => (value.space.channels[0]!.position = 0.5),
    ],
    [
      "overflow channel position",
      (value) => (value.space.channels[0]!.position = 4_294_967_296),
    ],
    [
      "zero exact unread count",
      (value) => (value.space.mentionUnread = { kind: "exact", count: 0 }),
    ],
    [
      "overflow exact unread count",
      (value) =>
        (value.space.channels[0]!.mentionUnread = {
          kind: "exact",
          count: 4_294_967_296,
        }),
    ],
    [
      "unknown unread reason",
      (value) =>
        (value.space.unread = {
          kind: "unknown",
          reason: "missing" as never,
        }),
    ],
    [
      "wrong unread shape",
      (value) => void Object.assign(value.space.unread, { count: 1 }),
    ],
    [
      "non-canonical category order",
      (value) => {
        value.space.categories.unshift({
          ...value.space.categories[0]!,
          categoryId: "d".repeat(64),
        });
      },
    ],
    [
      "non-canonical channel group order",
      (value) => {
        value.space.channels.unshift({
          ...value.space.channels[0]!,
          channelId: "d".repeat(64),
          categoryId: null,
        });
      },
    ],
    [
      "non-canonical channel ID order",
      (value) => {
        value.space.channels.push({
          ...value.space.channels[0]!,
          channelId: "1".repeat(64),
        });
      },
    ],
  ];

  it.each(invalidSpaceDetails)(
    "rejects invalid Space detail: %s",
    (_name, mutate) => {
      const value: SpaceDetailResponse = structuredClone(detail);
      mutate(value);
      expect(() => parseSpaceDetailResponse(value)).toThrow(/invalid/u);
    },
  );

  it("accepts exact UTF-8, u32, u64, unread, and ordering boundaries", () => {
    const value: SpaceDetailResponse = structuredClone(detail);
    value.revision = aboveSafeInteger;
    value.space.revision = "0";
    value.space.name = "🪨".repeat(32);
    value.space.categories = [
      {
        categoryId: "1".repeat(64),
        name: "é".repeat(50),
        position: 0,
        allowedActions: [],
      },
      {
        categoryId: "2".repeat(64),
        name: "n",
        position: 0,
        allowedActions: ["update", "archive"],
      },
    ];
    value.space.channels = [
      {
        ...value.space.channels[0]!,
        channelId: "3".repeat(64),
        name: "é".repeat(50),
        topic: "é".repeat(512),
        categoryId: "1".repeat(64),
        position: 4_294_967_295,
        unread: { kind: "none" },
        mentionUnread: { kind: "exact", count: 4_294_967_295 },
      },
      {
        ...value.space.channels[0]!,
        channelId: "4".repeat(64),
        categoryId: "2".repeat(64),
        position: 0,
      },
      {
        ...value.space.channels[0]!,
        channelId: "5".repeat(64),
        categoryId: null,
        position: 0,
      },
    ];
    value.space.usability = {
      access: "bootstrap_required",
      freshness: "catching_up_quiet",
      diagnostic: null,
    };

    expect(parseSpaceDetailResponse(value)).toBe(value);

    for (const avatarAsset of [
      "hub-avatar://localhost/v1/AAAAAAAAAAAAAAAAAAAAAA",
      "http://hub-avatar.localhost/v1/AAAAAAAAAAAAAAAAAAAAAA",
    ]) {
      value.space.avatarAsset = avatarAsset;
      expect(parseSpaceDetailResponse(value)).toBe(value);
    }

    const authorityId = (number: number) =>
      number.toString(16).padStart(64, "0");
    value.space.categories = Array.from({ length: 500 }, (_, index) => ({
      categoryId: authorityId(index + 1),
      name: "n",
      position: 0,
      allowedActions: [] as Array<"update" | "archive">,
    }));
    value.space.channels = value.space.categories.map((category, index) => ({
      ...value.space.channels[0]!,
      channelId: authorityId(index + 501),
      name: "n",
      topic: "",
      position: 0,
      categoryId: category.categoryId,
      allowedActions: [] as Array<"update" | "archive">,
      unread: { kind: "none" } as const,
      mentionUnread: { kind: "none" } as const,
    }));
    expect(parseSpaceDetailResponse(value)).toBe(value);
  });

  it("passes nullable and older-page cursors using exact registered arguments", async () => {
    vi.mocked(invoke).mockResolvedValue(conversationPage);

    const newest = await getConversationPage("peer-id", null);
    expect(invoke).toHaveBeenLastCalledWith("get_conversation_page", {
      peerAccountId: "peer-id",
      beforeSeq: null,
    });
    expect(newest.nextBeforeSeq).toBe("9007199254740993");
    expect(newest.messages[0]?.archiveSeq).toBe("18446744073709551614");

    await getConversationPage("peer-id", newest.nextBeforeSeq);
    expect(invoke).toHaveBeenLastCalledWith("get_conversation_page", {
      peerAccountId: "peer-id",
      beforeSeq: "9007199254740993",
    });
  });

  it("keeps read-through archive sequences as decimal strings", async () => {
    vi.mocked(invoke).mockResolvedValue({
      revision: 13,
      readThroughSeq: "18446744073709551615",
    });

    const result = await markConversationRead(
      "peer-id",
      "18446744073709551614",
    );

    expect(invoke).toHaveBeenLastCalledWith("mark_conversation_read", {
      peerAccountId: "peer-id",
      archiveSeq: "18446744073709551614",
    });
    expect(result.readThroughSeq).toBe("18446744073709551615");
  });

  it("binds local clear to only the peer account id", async () => {
    vi.mocked(invoke).mockResolvedValue({ revision: 14, removed: 2 });

    expect(await clearConversationHistory("peer-id")).toEqual({
      revision: 14,
      removed: 2,
    });
    expect(invoke).toHaveBeenLastCalledWith("clear_conversation_history", {
      peerAccountId: "peer-id",
    });
  });

  it("preserves the stable message history error code", () => {
    expect(commandErrorCode({ code: "message_history_failed" })).toBe(
      "message_history_failed",
    );
  });

  it("retains only closed backend diagnostics", () => {
    expect(commandErrorDiagnostic({ diagnostic: "terminal_governance" })).toBe(
      "terminal_governance",
    );
    for (const diagnostic of [
      null,
      "",
      "TerminalGovernance",
      "raw path C:\\private",
      "x".repeat(129),
      { toString: () => "terminal_governance" },
    ]) expect(commandErrorDiagnostic({ diagnostic })).toBeNull();
  });

  it.each(["platform_vault_unavailable", "platform_vault_access_failed"])(
    "preserves the stable platform vault error code %s",
    (code) => {
      expect(commandErrorCode({ code })).toBe(code);
    },
  );
});

describe("Space share-link bridge contract", () => {
  const spaceId = "a".repeat(64);
  const linkText = "hubspace1:AA";
  const resumeRef = `hubspacejoin1:${"A".repeat(92)}`;

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("binds each share-link command to exact camelCase arguments", async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce({ linkText })
      .mockResolvedValueOnce({ linkText, roomRevision: "7" })
      .mockResolvedValueOnce({ linkText, roomRevision: "8" })
      .mockResolvedValueOnce({ roomRevision: "9" });

    expect(await exportOpenSpaceLink(spaceId)).toEqual({ linkText });
    expect(invoke).toHaveBeenLastCalledWith("export_open_space_link", { spaceId });

    await createApprovalSpaceLink(spaceId, "6");
    expect(invoke).toHaveBeenLastCalledWith("create_approval_space_link", {
      spaceId,
      expectedRoomRevision: "6",
    });

    await rotateApprovalSpaceLink(spaceId, "7");
    expect(invoke).toHaveBeenLastCalledWith("rotate_approval_space_link", {
      spaceId,
      expectedRoomRevision: "7",
    });

    await revokeApprovalSpaceLink(spaceId, "8");
    expect(invoke).toHaveBeenLastCalledWith("revoke_approval_space_link", {
      spaceId,
      expectedRoomRevision: "8",
    });
  });

  it("keeps joined and durable request-stored outcomes distinct", async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce({ outcome: "joined", spaceId })
      .mockResolvedValueOnce({ outcome: "request_stored", spaceId, resumeRef })
      .mockResolvedValueOnce({ status: "pending", spaceId });

    expect(await joinSpaceLink(linkText)).toEqual({ outcome: "joined", spaceId });
    expect(invoke).toHaveBeenLastCalledWith("join_space_link", { linkText });
    expect(await joinSpaceLink(linkText)).toEqual({
      outcome: "request_stored",
      spaceId,
      resumeRef,
    });
    expect(await resumeSpaceApprovalJoin(resumeRef)).toEqual({
      status: "pending",
      spaceId,
    });
    expect(invoke).toHaveBeenLastCalledWith("resume_space_approval_join", {
      resumeRef,
    });
  });

  it("rejects extra fields, open pending, and malformed opaque references", async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce({ linkText, endpointId: "leak" })
      .mockResolvedValueOnce({ outcome: "pending", spaceId })
      .mockResolvedValueOnce({ outcome: "request_stored", spaceId, resumeRef: "raw-digest" })
      .mockResolvedValueOnce({ status: "accepted", spaceId });

    await expect(exportOpenSpaceLink(spaceId)).rejects.toThrow("invalid");
    await expect(joinSpaceLink(linkText)).rejects.toThrow("outcome");
    await expect(joinSpaceLink(linkText)).rejects.toThrow("resume ref");
    await expect(resumeSpaceApprovalJoin(resumeRef)).rejects.toThrow("status");
  });
});

describe("spaces query bridge contract", () => {
  const aboveSafeInteger = "18446744073709551615";
  const governanceExpectedRevision = "9007199254740993";
  const governanceResponseRevision = "9007199254740994";
  const accountAuthorityId = "9".repeat(64);
  const spaceAuthorityId = "a".repeat(64);
  const channelId = "b".repeat(64);
  const categoryId = "c".repeat(64);
  const approvalRequestNonce = "d".repeat(64);
  const approvalGrantOperationId = "e".repeat(64);
  const spacesPage = {
    revision: aboveSafeInteger,
    accountId: accountAuthorityId,
    spaces: [
      {
        spaceId: spaceAuthorityId,
        revision: "9007199254740993",
        name: "Cave",
        avatarAsset: "hub-avatar://localhost/v1/AAAAAAAAAAAAAAAAAAAAAA",
        visibility: "unlisted",
        joinPolicy: "approval_required",
        role: "owner",
        usability: {
          access: "locally_usable",
          freshness: "current",
          diagnostic: null,
        },
        unread: { kind: "exact", count: 2 },
        mentionUnread: { kind: "none" },
      },
    ],
    nextCursor: `0101${"01".repeat(96)}`,
  } satisfies SpacesPageResponse;
  const detail = {
    revision: aboveSafeInteger,
    space: {
      spaceId: spaceAuthorityId,
      revision: "9007199254740993",
      name: "Cave",
      avatarAsset: null,
      visibility: "unlisted",
      joinPolicy: "approval_required",
      role: "owner",
      isMember: true,
      isBanned: false,
      categories: [
        {
          categoryId,
          name: "Roadmap",
          position: 0,
          allowedActions: ["update", "archive"],
        },
      ],
      channels: [
        {
          channelId,
          kind: "text",
          name: "general",
          topic: null,
          position: 0,
          categoryId,
          archived: false,
          allowedActions: ["update", "archive"],
          unread: {
            kind: "marker_only",
            reason: "retention_boundary",
          },
          mentionUnread: { kind: "exact", count: 1 },
        },
      ],
      capabilities: ["send_messages", "manage_channels"],
      messageAuthoring: {
        kind: "ready",
        expectedRoomRevision: "9007199254740993",
      },
      usability: {
        access: "locally_usable",
        freshness: "stale",
        diagnostic: {
          lane: "room_sync",
          failure: "background_unavailable",
        },
      },
      unread: { kind: "unknown", reason: "incomplete_aggregate" },
      mentionUnread: { kind: "exact", count: 1 },
    },
  } satisfies SpaceDetailResponse;
  const messagesPage = {
    revision: aboveSafeInteger,
    spaceId: "space-id",
    channelId: "channel-id",
    spaceRevision: "9007199254740993",
    messages: [
      {
        messageId: "message-id",
        authorAccountId: "author-id",
        createdAtMs: "9007199254740995",
        logicalOrder: "9007199254740996",
        text: "hello",
        mentionedAccountIds: ["1".repeat(64)],
        attentionMentionedAccountIds: ["2".repeat(64)],
        attachments: [
          {
            attachmentId: "3".repeat(64),
            ciphertextBytes: "9007199254740993",
          },
        ],
        edited: false,
        deleted: false,
        pinned: false,
        reactions: [{ accountId: "peer-id", reaction: "stone" }],
        threadParentMessageId: null,
        allowedActions: [
          "edit",
          "delete",
          "add_reaction",
          "remove_reaction",
          "pin",
          "unpin",
        ],
      },
    ],
    nextCursor: "020304",
  } satisfies SpaceMessagesPageResponse;
  const searchPage = {
    revision: aboveSafeInteger,
    spaceId: "space-id",
    channelId: "channel-id",
    spaceRevision: "9007199254740993",
    results: messagesPage.messages,
    nextCursor: "07".repeat(110),
  } satisfies SpaceMessageSearchPageResponse;
  const incomingPage = {
    revision: aboveSafeInteger,
    accountId: "account-id",
    direction: "incoming",
    records: [
      {
        direction: "incoming",
        spaceId: "space-id",
        inviteOperationId: "invite-id",
        inviterAccountId: "inviter-id",
        targetAccountId: "account-id",
        name: "Cave",
        visibility: "unlisted",
        receivedAtMs: "9007199254740997",
        inviteState: "active",
        joinDeliveryState: "not_started",
        membershipState: "not_member",
        allowedActions: ["accept"],
      },
    ],
    nextCursor: "030405",
  } satisfies IncomingSpaceInvitesPageResponse;
  const outgoingPage = {
    revision: aboveSafeInteger,
    accountId: "account-id",
    direction: "outgoing",
    records: [
      {
        direction: "outgoing",
        spaceId: "space-id",
        inviteOperationId: "invite-id",
        inviterAccountId: "account-id",
        targetAccountId: "target-id",
        name: "Cave",
        visibility: "unlisted",
        authoredAtMs: "9007199254740998",
        dispatchedAtMs: null,
        inviteState: "active",
        inviteDeliveryState: "pending",
        allowedActions: ["revoke"],
      },
    ],
    nextCursor: "040506",
  } satisfies OutgoingSpaceInvitesPageResponse;
  const joinRequestsPage = {
    revision: aboveSafeInteger,
    accountId: "account-id",
    spaceId: "space-id",
    spaceRevision: "9007199254740993",
    records: [
      {
        spaceId: "space-id",
        requesterAccountId: "requester-id",
        inviteOperationId: "invite-id",
        requestNonce: "nonce-id",
        requestedAtMs: "9007199254740999",
        state: "pending",
        allowedActions: ["approve"],
      },
    ],
    nextCursor: "050607",
  } satisfies SpaceJoinRequestsPageResponse;
  const membersPage = {
    revision: aboveSafeInteger,
    accountId: "account-id",
    spaceId: "space-id",
    spaceRevision: "9007199254740993",
    members: [
      {
        accountId: "member-id",
        role: "admin",
        profile: {
          displayName: "Ada",
          status: null,
          avatarAsset: null,
        },
        allowedActions: [
          "grant_admin",
          "revoke_admin",
          "transfer_ownership",
          "remove",
          "ban",
        ],
      },
      {
        accountId: "unprojected-member-id",
        role: "member",
        profile: null,
        allowedActions: [],
      },
    ],
    bans: [
      {
        accountId: "banned-id",
        bannedAtOperationId: "ban-operation-id",
      },
    ],
    nextCursor: "opaque-member-cursor",
  } satisfies SpaceMembersPageResponse;
  const createdSpace = {
    spaceId: "space-id",
    roomRevision: aboveSafeInteger,
    write: "inserted",
  } satisfies CreateSpaceResponse;
  const mutatedChannel = {
    spaceId: spaceAuthorityId,
    operationId: "d".repeat(64),
    roomRevision: aboveSafeInteger,
    write: "inserted",
    archived: false,
    channel: {
      channelId,
      kind: "text",
      name: "general",
      topic: null,
      position: 0,
      archived: false,
    },
  } satisfies SpaceChannelMutationResponse;
  const mutatedCategory = {
    spaceId: "a".repeat(64),
    operationId: "b".repeat(64),
    roomRevision: aboveSafeInteger,
    write: "inserted",
    archived: false,
    category: {
      categoryId,
      name: "Roadmap",
      position: 0,
      archived: false,
    },
  } satisfies SpaceCategoryMutationResponse;
  const governanceMutation = {
    spaceId: spaceAuthorityId,
    targetAccountId: accountAuthorityId,
    action: "ban",
    operationId: "d".repeat(64),
    roomRevision: governanceResponseRevision,
    write: "inserted",
  } satisfies SpaceGovernanceMutationResponse;
  const invitedMutation = {
    ...governanceMutation,
    action: "invite",
  } satisfies SpaceGovernanceMutationResponse;
  const revokedInviteMutation = {
    ...governanceMutation,
    action: "revoke_invite",
  } satisfies SpaceGovernanceMutationResponse;
  const avatarMutation = {
    spaceId: "space-id",
    operationId: "avatar-operation-id",
    roomRevision: aboveSafeInteger,
    write: "inserted",
    name: "Cave",
    hasAvatar: true,
  } satisfies SpaceAvatarMutationResponse;
  const acceptedInvite = {
    spaceId: "space-id",
    inviteOperationId: "invite-id",
    requestNonce: "request-nonce",
    deliveryId: "delivery-id",
    deliveryRevision: 4_294_967_295,
    packetId: "packet-id",
    state: "pending",
    write: "inserted",
  } satisfies AcceptSpaceInviteResponse;
  const approvedJoinRequest = {
    spaceId: spaceAuthorityId,
    requesterAccountId: accountAuthorityId,
    requestNonce: approvalRequestNonce,
    grantOperationId: approvalGrantOperationId,
    roomRevision: governanceResponseRevision,
    write: "inserted",
  } satisfies ApproveSpaceJoinRequestResponse;

  beforeEach(() => {
    vi.mocked(invoke).mockReset();
  });

  it("uses exact registered query names and camelCase arguments", async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce(spacesPage)
      .mockResolvedValueOnce(detail)
      .mockResolvedValueOnce(messagesPage)
      .mockResolvedValueOnce(searchPage)
      .mockResolvedValueOnce(incomingPage)
      .mockResolvedValueOnce(outgoingPage)
      .mockResolvedValueOnce(joinRequestsPage)
      .mockResolvedValueOnce(membersPage);

    await expect(getSpacesPage(null, 25)).resolves.toBe(spacesPage);
    expect(invoke).toHaveBeenLastCalledWith("get_spaces_page", {
      cursor: null,
      limit: 25,
    });
    await getSpaceDetail("space-id");
    expect(invoke).toHaveBeenLastCalledWith("get_space_detail", {
      spaceId: "space-id",
    });
    await getSpaceMessages("space-id", "channel-id", "020304", 50);
    expect(invoke).toHaveBeenLastCalledWith("get_space_messages", {
      spaceId: "space-id",
      channelId: "channel-id",
      cursor: "020304",
      limit: 50,
    });
    const search = await searchSpaceMessages(
      "space-id",
      "channel-id",
      "  Cave  roadmap  ",
      "07".repeat(110),
      25,
    );
    expect(invoke).toHaveBeenLastCalledWith("search_space_messages", {
      spaceId: "space-id",
      channelId: "channel-id",
      query: "  Cave  roadmap  ",
      cursor: "07".repeat(110),
      limit: 25,
    });
    expect(search.results[0]?.messageId).toBe("message-id");
    expect(search.nextCursor).toHaveLength(220);
    await getIncomingSpaceInvitesPage("030405", 20);
    expect(invoke).toHaveBeenLastCalledWith("get_incoming_space_invites_page", {
      cursor: "030405",
      limit: 20,
    });
    await getOutgoingSpaceInvitesPage("040506", 20);
    expect(invoke).toHaveBeenLastCalledWith("get_outgoing_space_invites_page", {
      cursor: "040506",
      limit: 20,
    });
    await getSpaceJoinRequests("space-id", "050607", 20);
    expect(invoke).toHaveBeenLastCalledWith("get_space_join_requests", {
      spaceId: "space-id",
      cursor: "050607",
      limit: 20,
    });
    const members = await getSpaceMembers(
      "space-id",
      "opaque-member-cursor",
      20,
    );
    expect(invoke).toHaveBeenLastCalledWith("get_space_members", {
      spaceId: "space-id",
      cursor: "opaque-member-cursor",
      limit: 20,
    });
    expect(members.members[0]?.profile?.displayName).toBe("Ada");
    expect(members.members[1]?.profile).toBeNull();
    expect(members.bans[0]?.bannedAtOperationId).toBe("ban-operation-id");
  });

  it.each([
    [
      "missing page field",
      (value: SpacesPageResponse) =>
        delete (value as unknown as Record<string, unknown>).revision,
    ],
    [
      "extra summary field",
      (value: SpacesPageResponse) =>
        ((value.spaces[0] as unknown as Record<string, unknown>).endpoint =
          "leak"),
    ],
    [
      "missing usability",
      (value: SpacesPageResponse) =>
        delete (value.spaces[0] as unknown as Record<string, unknown>)
          .usability,
    ],
    [
      "extra usability field",
      (value: SpacesPageResponse) =>
        ((value.spaces[0]!.usability as unknown as Record<string, unknown>)[
          "health"
        ] = "healthy"),
    ],
    [
      "missing access",
      (value: SpacesPageResponse) =>
        delete (
          value.spaces[0]!.usability as unknown as Record<string, unknown>
        ).access,
    ],
    [
      "unknown access",
      (value: SpacesPageResponse) =>
        (value.spaces[0]!.usability.access = "available" as never),
    ],
    [
      "unknown freshness",
      (value: SpacesPageResponse) =>
        (value.spaces[0]!.usability.freshness = "delayed" as never),
    ],
    [
      "missing freshness",
      (value: SpacesPageResponse) =>
        delete (
          value.spaces[0]!.usability as unknown as Record<string, unknown>
        ).freshness,
    ],
    [
      "missing diagnostic",
      (value: SpacesPageResponse) =>
        delete (
          value.spaces[0]!.usability as unknown as Record<string, unknown>
        ).diagnostic,
    ],
    [
      "unknown diagnostic lane",
      (value: SpacesPageResponse) => {
        value.spaces[0]!.usability.diagnostic = {
          lane: "transport" as never,
          failure: "background_unavailable",
        };
      },
    ],
    [
      "extra diagnostic field",
      (value: SpacesPageResponse) => {
        value.spaces[0]!.usability.diagnostic = {
          lane: "room_sync",
          failure: "background_unavailable",
        };
        (
          value.spaces[0]!.usability.diagnostic as unknown as Record<
            string,
            unknown
          >
        ).peer = "leak";
      },
    ],
    [
      "unknown diagnostic failure",
      (value: SpacesPageResponse) => {
        value.spaces[0]!.usability.diagnostic = {
          lane: "room_sync",
          failure: "endpoint_unreachable" as never,
        };
      },
    ],
    [
      "noncanonical cursor",
      (value: SpacesPageResponse) => (value.nextCursor = "010203"),
    ],
  ])("rejects hostile Space list response: %s", async (_label, mutate) => {
    const value = structuredClone(spacesPage);
    mutate(value);
    vi.mocked(invoke).mockResolvedValue(value);

    await expect(getSpacesPage(null, 25)).rejects.toThrow(/invalid/u);
    expect(() => parseSpacesPageResponse(value)).toThrow(/invalid/u);
  });

  it("keeps every Space u64 field above the safe integer boundary as text", () => {
    expect(spacesPage.revision).toBe(aboveSafeInteger);
    expect(messagesPage.messages[0]?.createdAtMs).toBe("9007199254740995");
    expect(messagesPage.messages[0]?.logicalOrder).toBe("9007199254740996");
    expect(incomingPage.records[0]?.receivedAtMs).toBe("9007199254740997");
    expect(outgoingPage.records[0]?.authoredAtMs).toBe("9007199254740998");
    expect(joinRequestsPage.records[0]?.requestedAtMs).toBe("9007199254740999");
    expect(membersPage.revision).toBe(aboveSafeInteger);
    expect(membersPage.spaceRevision).toBe("9007199254740993");
    expect(createdSpace.roomRevision).toBe(aboveSafeInteger);
    expect(mutatedChannel.roomRevision).toBe(aboveSafeInteger);
    expect(governanceMutation.roomRevision).toBe(governanceResponseRevision);
    expect(approvedJoinRequest.roomRevision).toBe(governanceResponseRevision);
    expect(avatarMutation.roomRevision).toBe(aboveSafeInteger);
  });

  it("passes opaque avatar projections through without exposing blob metadata", () => {
    expect(spacesPage.spaces[0]?.avatarAsset).toBe(
      "hub-avatar://localhost/v1/AAAAAAAAAAAAAAAAAAAAAA",
    );
    expect(detail.space.avatarAsset).toBeNull();
    expect("blobHash" in spacesPage.spaces[0]!).toBe(false);
    expect("contentRef" in detail.space).toBe(false);
  });

  it("uses exact mutation names, camelCase arguments, and durable outcomes", async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce(createdSpace)
      .mockResolvedValueOnce(mutatedChannel)
      .mockResolvedValueOnce(mutatedChannel)
      .mockResolvedValueOnce(mutatedChannel);

    await expect(
      createSpace("Cave", "unlisted", "approval_required"),
    ).resolves.toEqual(createdSpace);
    expect(invoke).toHaveBeenLastCalledWith("create_space", {
      name: "Cave",
      visibility: "unlisted",
      joinPolicy: "approval_required",
    });

    await expect(
      createSpaceChannel("space-id", "general", null, 0),
    ).resolves.toEqual(mutatedChannel);
    expect(invoke).toHaveBeenLastCalledWith("create_space_channel", {
      spaceId: "space-id",
      name: "general",
      topic: null,
      position: 0,
    });

    await expect(
      updateSpaceChannel(
        "space-id",
        "channel-id",
        aboveSafeInteger,
        null,
        { kind: "clear" },
        null,
      ),
    ).resolves.toEqual(mutatedChannel);
    expect(invoke).toHaveBeenLastCalledWith("update_space_channel", {
      spaceId: "space-id",
      channelId: "channel-id",
      expectedRoomRevision: aboveSafeInteger,
      name: null,
      topic: { kind: "clear" },
      position: null,
    });

    await expect(
      archiveSpaceChannel("space-id", "channel-id", aboveSafeInteger),
    ).resolves.toEqual(mutatedChannel);
    expect(invoke).toHaveBeenLastCalledWith("archive_space_channel", {
      spaceId: "space-id",
      channelId: "channel-id",
      expectedRoomRevision: aboveSafeInteger,
    });
  });

  it.each([
    { kind: "unchanged" } as const,
    { kind: "set", value: "Roadmap" } as const,
    { kind: "clear" } as const,
  ])("preserves Space channel topic change $kind", async (topic) => {
    vi.mocked(invoke).mockResolvedValue(mutatedChannel);

    await updateSpaceChannel(
      "space-id",
      "channel-id",
      aboveSafeInteger,
      null,
      topic,
      null,
    );

    expect(invoke).toHaveBeenLastCalledWith("update_space_channel", {
      spaceId: "space-id",
      channelId: "channel-id",
      expectedRoomRevision: aboveSafeInteger,
      name: null,
      topic,
      position: null,
    });
  });

  it("accepts only exact authoritative channel mutation DTOs", () => {
    expect(parseSpaceChannelMutationResponse(mutatedChannel)).toEqual(
      mutatedChannel,
    );

    const malformed = [
      { ...mutatedChannel, unexpected: true },
      (() => {
        const { operationId: _operationId, ...response } = mutatedChannel;
        return response;
      })(),
      { ...mutatedChannel, spaceId: spaceAuthorityId.toUpperCase() },
      { ...mutatedChannel, operationId: "0".repeat(64) },
      { ...mutatedChannel, roomRevision: "01" },
      { ...mutatedChannel, roomRevision: "18446744073709551616" },
      { ...mutatedChannel, write: "no_change" },
      { ...mutatedChannel, archived: "false" },
      {
        ...mutatedChannel,
        channel: {
          ...mutatedChannel.channel,
          channelId: channelId.toUpperCase(),
        },
      },
      {
        ...mutatedChannel,
        channel: { ...mutatedChannel.channel, kind: "voice" },
      },
      { ...mutatedChannel, channel: { ...mutatedChannel.channel, topic: 1 } },
      { ...mutatedChannel, channel: { ...mutatedChannel.channel, topic: "" } },
      {
        ...mutatedChannel,
        channel: { ...mutatedChannel.channel, position: 4_294_967_296 },
      },
      {
        ...mutatedChannel,
        channel: { ...mutatedChannel.channel, archived: true },
      },
      {
        ...mutatedChannel,
        channel: { ...mutatedChannel.channel, allowedActions: ["update"] },
      },
      {
        ...mutatedChannel,
        channel: { ...mutatedChannel.channel, unread: { kind: "none" } },
      },
    ];

    for (const value of malformed) {
      expect(() => parseSpaceChannelMutationResponse(value)).toThrow();
    }
  });

  it("uses category command names and refreshes authoritative detail after assignment", async () => {
    const clearDetail = {
      ...detail,
      space: {
        ...detail.space,
        channels: [{ ...detail.space.channels[0]!, categoryId: null }],
      },
    } satisfies SpaceDetailResponse;
    vi.mocked(invoke)
      .mockResolvedValueOnce(mutatedCategory)
      .mockResolvedValueOnce(mutatedCategory)
      .mockResolvedValueOnce({ ...mutatedCategory, archived: true })
      .mockResolvedValueOnce(mutatedChannel)
      .mockResolvedValueOnce(clearDetail)
      .mockResolvedValueOnce(mutatedChannel)
      .mockResolvedValueOnce(detail);

    await expect(
      createSpaceCategory("space-id", "Roadmap", 0),
    ).resolves.toEqual(mutatedCategory);
    expect(invoke).toHaveBeenLastCalledWith("create_space_category", {
      spaceId: "space-id",
      name: "Roadmap",
      position: 0,
    });

    await expect(
      updateSpaceCategory(
        "space-id",
        categoryId,
        aboveSafeInteger,
        "Planning",
        null,
      ),
    ).resolves.toEqual(mutatedCategory);
    expect(invoke).toHaveBeenLastCalledWith("update_space_category", {
      spaceId: "space-id",
      categoryId,
      expectedRoomRevision: aboveSafeInteger,
      name: "Planning",
      position: null,
    });

    await expect(
      archiveSpaceCategory("space-id", categoryId, aboveSafeInteger),
    ).resolves.toMatchObject({ archived: true });
    expect(invoke).toHaveBeenLastCalledWith("archive_space_category", {
      spaceId: "space-id",
      categoryId,
      expectedRoomRevision: aboveSafeInteger,
    });

    await expect(
      assignSpaceChannelCategory(
        "space-id",
        "channel-id",
        { kind: "clear" },
        aboveSafeInteger,
      ),
    ).resolves.toEqual(mutatedChannel);
    expect(invoke).toHaveBeenLastCalledWith("assign_space_channel_category", {
      spaceId: "space-id",
      channelId: "channel-id",
      assignment: { kind: "clear" },
      expectedRoomRevision: aboveSafeInteger,
    });

    await expect(getSpaceDetail("space-id")).resolves.toEqual(clearDetail);
    expect(clearDetail.space.channels[0]?.categoryId).toBeNull();

    await expect(
      assignSpaceChannelCategory(
        "space-id",
        "channel-id",
        { kind: "set", categoryId },
        aboveSafeInteger,
      ),
    ).resolves.toEqual(mutatedChannel);
    expect(invoke).toHaveBeenLastCalledWith("assign_space_channel_category", {
      spaceId: "space-id",
      channelId: "channel-id",
      assignment: { kind: "set", categoryId },
      expectedRoomRevision: aboveSafeInteger,
    });

    await expect(getSpaceDetail("space-id")).resolves.toEqual(detail);
    expect(detail.space.channels[0]?.categoryId).toBe(categoryId);
    expect("categoryId" in mutatedChannel.channel).toBe(false);
  });

  it("rejects malformed category DTOs, revisions, assignments, and detail shapes", async () => {
    expect(() =>
      updateSpaceCategory(
        "space-id",
        "not-a-category",
        aboveSafeInteger,
        null,
        0,
      ),
    ).toThrow("categoryId is invalid");
    expect(() =>
      archiveSpaceCategory(
        "space-id",
        categoryId,
        9007199254740992 as unknown as string,
      ),
    ).toThrow("expectedRoomRevision is invalid");
    expect(() =>
      assignSpaceChannelCategory(
        "space-id",
        "channel-id",
        { kind: "unchanged" } as unknown as { kind: "clear" },
        aboveSafeInteger,
      ),
    ).toThrow("kind is invalid");

    vi.mocked(invoke).mockResolvedValueOnce({
      ...mutatedCategory,
      category: { ...mutatedCategory.category, unexpected: true },
    });
    await expect(createSpaceCategory("space-id", "Roadmap", 0)).rejects.toThrow(
      "shape is invalid",
    );

    vi.mocked(invoke).mockResolvedValueOnce({
      ...detail,
      space: {
        ...detail.space,
        channels: [{ ...detail.space.channels[0]!, categoryId: "malformed" }],
      },
    });
    await expect(getSpaceDetail("space-id")).rejects.toThrow(
      "categoryId is invalid",
    );
  });

  it("uses exact avatar mutation names and camelCase arguments", async () => {
    vi.mocked(invoke)
      .mockResolvedValueOnce(avatarMutation)
      .mockResolvedValueOnce({
        ...avatarMutation,
        operationId: null,
        write: "already_applied",
        hasAvatar: false,
      } satisfies SpaceAvatarMutationResponse);

    await expect(
      setSpaceAvatar("space-id", aboveSafeInteger, "iVBORw0KGgo="),
    ).resolves.toEqual(avatarMutation);
    expect(invoke).toHaveBeenLastCalledWith("set_space_avatar", {
      spaceId: "space-id",
      expectedRoomRevision: aboveSafeInteger,
      avatarBase64: "iVBORw0KGgo=",
    });

    await expect(
      removeSpaceAvatar("space-id", aboveSafeInteger),
    ).resolves.toMatchObject({
      operationId: null,
      write: "already_applied",
      hasAvatar: false,
    });
    expect(invoke).toHaveBeenLastCalledWith("remove_space_avatar", {
      spaceId: "space-id",
      expectedRoomRevision: aboveSafeInteger,
    });
  });

  it("uses lifecycle mutation names, exact targets, and nested governance discriminants", async () => {
    const governanceChange = {
      kind: "ban",
      targetAccountId: accountAuthorityId,
    } satisfies SpaceGovernanceChange;
    vi.mocked(invoke)
      .mockResolvedValueOnce(invitedMutation)
      .mockResolvedValueOnce(revokedInviteMutation)
      .mockResolvedValueOnce(acceptedInvite)
      .mockResolvedValueOnce(approvedJoinRequest)
      .mockResolvedValueOnce(governanceMutation);

    await expect(
      inviteSpaceMember(
        spaceAuthorityId,
        accountAuthorityId,
        governanceExpectedRevision,
      ),
    ).resolves.toEqual(invitedMutation);
    expect(invoke).toHaveBeenLastCalledWith("invite_space_member", {
      spaceId: spaceAuthorityId,
      targetAccountId: accountAuthorityId,
      expectedRoomRevision: governanceExpectedRevision,
    });

    await expect(
      revokeSpaceInvite(
        spaceAuthorityId,
        accountAuthorityId,
        governanceExpectedRevision,
      ),
    ).resolves.toEqual(revokedInviteMutation);
    expect(invoke).toHaveBeenLastCalledWith("revoke_space_invite", {
      spaceId: spaceAuthorityId,
      targetAccountId: accountAuthorityId,
      expectedRoomRevision: governanceExpectedRevision,
    });

    await expect(acceptSpaceInvite("space-id", "invite-id")).resolves.toEqual(
      acceptedInvite,
    );
    expect(invoke).toHaveBeenLastCalledWith("accept_space_invite", {
      spaceId: "space-id",
      inviteOperationId: "invite-id",
    });

    await expect(
      approveSpaceJoinRequest(
        spaceAuthorityId,
        accountAuthorityId,
        approvalRequestNonce,
        governanceExpectedRevision,
      ),
    ).resolves.toEqual(approvedJoinRequest);
    expect(invoke).toHaveBeenLastCalledWith("approve_space_join_request", {
      spaceId: spaceAuthorityId,
      requesterAccountId: accountAuthorityId,
      requestNonce: approvalRequestNonce,
      expectedRoomRevision: governanceExpectedRevision,
    });

    await expect(
      changeSpaceGovernance(
        spaceAuthorityId,
        governanceExpectedRevision,
        governanceChange,
      ),
    ).resolves.toEqual(governanceMutation);
    expect(invoke).toHaveBeenLastCalledWith("change_space_governance", {
      spaceId: spaceAuthorityId,
      expectedRoomRevision: governanceExpectedRevision,
      change: governanceChange,
    });
  });

  it.each([
    ["wrong space", { ...invitedMutation, spaceId: "e".repeat(64) }],
    ["wrong target", { ...invitedMutation, targetAccountId: "e".repeat(64) }],
    ["wrong action", { ...invitedMutation, action: "ban" }],
    ["zero operation", { ...invitedMutation, operationId: "0".repeat(64) }],
    ["inserted without operation", { ...invitedMutation, operationId: null }],
    [
      "inserted at expected revision",
      { ...invitedMutation, roomRevision: governanceExpectedRevision },
    ],
    [
      "inserted behind expected revision",
      { ...invitedMutation, roomRevision: "9007199254740992" },
    ],
    [
      "invite no-change without existing operation",
      {
        ...invitedMutation,
        operationId: null,
        roomRevision: governanceExpectedRevision,
        write: "no_change",
      },
    ],
    [
      "invite no-change behind expected revision",
      {
        ...invitedMutation,
        roomRevision: "9007199254740992",
        write: "no_change",
      },
    ],
    ["secret field", { ...invitedMutation, endpoint: "127.0.0.1" }],
  ])("rejects hostile governance response: %s", async (_label, hostile) => {
    vi.mocked(invoke).mockResolvedValue(hostile);

    await expect(
      inviteSpaceMember(
        spaceAuthorityId,
        accountAuthorityId,
        governanceExpectedRevision,
      ),
    ).rejects.toThrow(/invalid/u);
  });

  it.each([
    [
      "non-invite no-change with operation",
      {
        ...governanceMutation,
        roomRevision: governanceExpectedRevision,
        write: "no_change",
      },
    ],
    [
      "non-invite no-change behind expected revision",
      {
        ...governanceMutation,
        operationId: null,
        roomRevision: "9007199254740992",
        write: "no_change",
      },
    ],
  ])("rejects hostile governance action semantics: %s", async (_label, hostile) => {
    vi.mocked(invoke).mockResolvedValue(hostile);

    await expect(
      changeSpaceGovernance(spaceAuthorityId, governanceExpectedRevision, {
        kind: "ban",
        targetAccountId: accountAuthorityId,
      }),
    ).rejects.toThrow(/invalid/u);
  });

  it("accepts exact action-specific no-change operation semantics", async () => {
    const repeatedInvite = {
      ...invitedMutation,
      roomRevision: governanceExpectedRevision,
      write: "no_change",
    } satisfies SpaceGovernanceMutationResponse;
    const repeatedRevoke = {
      ...revokedInviteMutation,
      operationId: null,
      roomRevision: governanceExpectedRevision,
      write: "no_change",
    } satisfies SpaceGovernanceMutationResponse;
    const repeatedBan = {
      ...governanceMutation,
      operationId: null,
      roomRevision: governanceResponseRevision,
      write: "no_change",
    } satisfies SpaceGovernanceMutationResponse;
    vi.mocked(invoke)
      .mockResolvedValueOnce(repeatedInvite)
      .mockResolvedValueOnce(repeatedRevoke)
      .mockResolvedValueOnce(repeatedBan);

    await expect(
      inviteSpaceMember(
        spaceAuthorityId,
        accountAuthorityId,
        governanceExpectedRevision,
      ),
    ).resolves.toEqual(repeatedInvite);
    await expect(
      revokeSpaceInvite(
        spaceAuthorityId,
        accountAuthorityId,
        governanceExpectedRevision,
      ),
    ).resolves.toEqual(repeatedRevoke);
    await expect(
      changeSpaceGovernance(spaceAuthorityId, governanceExpectedRevision, {
        kind: "ban",
        targetAccountId: accountAuthorityId,
      }),
    ).resolves.toEqual(repeatedBan);
  });

  it("rejects inherited governance action and invalid request scope before invoke", async () => {
    const { action: _action, ...withoutAction } = invitedMutation;
    vi.mocked(invoke).mockResolvedValue(
      Object.assign(Object.create({ action: "invite" }), withoutAction),
    );
    await expect(
      inviteSpaceMember(
        spaceAuthorityId,
        accountAuthorityId,
        governanceExpectedRevision,
      ),
    ).rejects.toThrow(/invalid/u);

    expect(() =>
      inviteSpaceMember("space", accountAuthorityId, aboveSafeInteger),
    ).toThrow(/invalid/u);
    expect(() =>
      changeSpaceGovernance(spaceAuthorityId, "01", {
        kind: "ban",
        targetAccountId: accountAuthorityId,
      }),
    ).toThrow(/invalid/u);
    expect(() =>
      changeSpaceGovernance(spaceAuthorityId, aboveSafeInteger, {
        kind: "invite" as never,
        targetAccountId: accountAuthorityId,
      }),
    ).toThrow(/invalid/u);
  });

  it("preserves nullable lifecycle no-change and exact accept/approval outcomes", () => {
    const unchanged = {
      ...governanceMutation,
      operationId: null,
      write: "no_change",
    } satisfies SpaceGovernanceMutationResponse;
    const alreadyAccepted = {
      ...acceptedInvite,
      state: "retired",
      write: "already_accepted",
    } satisfies AcceptSpaceInviteResponse;
    const alreadyApproved = {
      ...approvedJoinRequest,
      write: "already_approved",
    } satisfies ApproveSpaceJoinRequestResponse;

    expect(unchanged.operationId).toBeNull();
    expect(unchanged.roomRevision).toBe(governanceResponseRevision);
    expect(alreadyAccepted.deliveryRevision).toBe(4_294_967_295);
    expect(alreadyAccepted.write).toBe("already_accepted");
    expect(alreadyApproved.roomRevision).toBe(governanceResponseRevision);
    expect(alreadyApproved.write).toBe("already_approved");
  });

  it.each([
    ["wrong space", { ...approvedJoinRequest, spaceId: "f".repeat(64) }],
    [
      "wrong requester",
      { ...approvedJoinRequest, requesterAccountId: "f".repeat(64) },
    ],
    ["wrong nonce", { ...approvedJoinRequest, requestNonce: "f".repeat(64) }],
    ["zero nonce", { ...approvedJoinRequest, requestNonce: "0".repeat(64) }],
    [
      "zero grant operation",
      { ...approvedJoinRequest, grantOperationId: "0".repeat(64) },
    ],
    [
      "inserted at expected revision",
      { ...approvedJoinRequest, roomRevision: governanceExpectedRevision },
    ],
    ["unknown write", { ...approvedJoinRequest, write: "approved" }],
    ["secret field", { ...approvedJoinRequest, bootstrapNonce: "secret" }],
  ])("rejects hostile join approval response: %s", async (_label, hostile) => {
    vi.mocked(invoke).mockResolvedValue(hostile);

    await expect(
      approveSpaceJoinRequest(
        spaceAuthorityId,
        accountAuthorityId,
        approvalRequestNonce,
        governanceExpectedRevision,
      ),
    ).rejects.toThrow(/invalid/u);
  });

  it("rejects inherited approval identity and accepts an older exact retry", async () => {
    const { requestNonce: _requestNonce, ...withoutNonce } = approvedJoinRequest;
    vi.mocked(invoke)
      .mockResolvedValueOnce(
        Object.assign(Object.create({ requestNonce: approvalRequestNonce }), withoutNonce),
      )
      .mockResolvedValueOnce({
        ...approvedJoinRequest,
        roomRevision: "1",
        write: "already_approved",
      });

    await expect(
      approveSpaceJoinRequest(
        spaceAuthorityId,
        accountAuthorityId,
        approvalRequestNonce,
        governanceExpectedRevision,
      ),
    ).rejects.toThrow(/invalid/u);
    await expect(
      approveSpaceJoinRequest(
        spaceAuthorityId,
        accountAuthorityId,
        approvalRequestNonce,
        governanceExpectedRevision,
      ),
    ).resolves.toMatchObject({ roomRevision: "1", write: "already_approved" });
  });

  it("sends typed text and explicit mention identities", async () => {
    const sent = {
      spaceId: "space-id",
      channelId: "channel-id",
      messageId: "message-id",
      operationId: "operation-id",
      roomRevision: "18446744073709551615",
      write: "inserted",
      outboxWrite: "enqueued",
      durabilityState: "pending",
    } satisfies SendSpaceMessageResponse;
    vi.mocked(invoke).mockResolvedValue(sent);

    expect(
      await sendSpaceMessage("space-id", "channel-id", {
        expectedRoomRevision: "18446744073709551614",
        text: "hello",
        mentionedAccountIds: ["1".repeat(64)],
        attachmentSelection: null,
      }),
    ).toEqual(sent);
    expect(invoke).toHaveBeenLastCalledWith("send_space_message", {
      spaceId: "space-id",
      channelId: "channel-id",
      expectedRoomRevision: "18446744073709551614",
      text: "hello",
      mentionedAccountIds: ["1".repeat(64)],
      attachmentSelection: null,
    });
  });

  it("sends an exact attachment selection ref and rejects hostile refs before invoke", async () => {
    const selectionToken = `${"B".repeat(42)}A`;
    const sent = {
      spaceId: "space-id",
      channelId: "channel-id",
      messageId: "message-id",
      operationId: "operation-id",
      roomRevision: "2",
      write: "inserted",
      outboxWrite: "enqueued",
      durabilityState: "pending",
    } satisfies SendSpaceMessageResponse;
    vi.mocked(invoke).mockResolvedValue(sent);
    await sendSpaceMessage("space-id", "channel-id", {
      expectedRoomRevision: "1",
      text: null,
      mentionedAccountIds: [],
      attachmentSelection: { selectionToken, generation: 7 },
    });
    expect(invoke).toHaveBeenLastCalledWith("send_space_message", {
      spaceId: "space-id",
      channelId: "channel-id",
      expectedRoomRevision: "1",
      text: null,
      mentionedAccountIds: [],
      attachmentSelection: { selectionToken, generation: 7 },
    });

    vi.mocked(invoke).mockClear();
    for (const attachmentSelection of [
      { selectionToken: "opaque", generation: 0 },
      { selectionToken, generation: -1 },
      { selectionToken, generation: 0, extra: true },
    ]) {
      expect(() =>
        sendSpaceMessage("space-id", "channel-id", {
          expectedRoomRevision: "1",
          text: null,
          mentionedAccountIds: [],
          attachmentSelection,
        }),
      ).toThrow();
    }
    expect(invoke).not.toHaveBeenCalled();
  });

  it("picks, removes, and discards exact opaque Space attachment selections", async () => {
    const selectionToken = `${"B".repeat(42)}A`;
    const selection = {
      selectionToken,
      files: [
        { fileName: "notes.txt", sizeBytes: "42" },
        { fileName: "other.txt", sizeBytes: "7" },
      ],
      expiresAtMs: "18446744073709551615",
      generation: 0,
    };
    const remaining = {
      ...selection,
      files: [{ fileName: "other.txt", sizeBytes: "7" }],
      generation: 1,
    };
    vi.mocked(invoke)
      .mockResolvedValueOnce(selection)
      .mockResolvedValueOnce({ selection: remaining })
      .mockResolvedValueOnce({ discarded: true });

    expect(await pickSpaceAttachments("space-id", "channel-id")).toEqual(
      selection,
    );
    expect(invoke).toHaveBeenNthCalledWith(1, "pick_space_attachments", {
      spaceId: "space-id",
      channelId: "channel-id",
    });
    expect(
      await removeSpaceAttachmentSelectionFile(
        "space-id",
        "channel-id",
        selection,
        0,
      ),
    ).toEqual({ selection: remaining });
    expect(invoke).toHaveBeenNthCalledWith(
      2,
      "remove_space_attachment_selection_file",
      {
        spaceId: "space-id",
        channelId: "channel-id",
        selectionToken,
        attachmentIndex: 0,
        expectedSelectionGeneration: 0,
      },
    );
    await discardSpaceAttachmentSelection(
      "space-id",
      "channel-id",
      selectionToken,
    );
    expect(invoke).toHaveBeenNthCalledWith(
      3,
      "discard_space_attachment_selection",
      {
        spaceId: "space-id",
        channelId: "channel-id",
        selectionToken,
      },
    );
  });

  it("accepts null after removing the last Space attachment selection file", async () => {
    const selectionToken = `${"B".repeat(42)}A`;
    const finalSelection = {
      selectionToken,
      files: [{ fileName: "only.txt", sizeBytes: "1" }],
      expiresAtMs: "5",
      generation: 4_294_967_295,
    };
    vi.mocked(invoke).mockResolvedValue({ selection: null });
    await expect(
      removeSpaceAttachmentSelectionFile(
        "space-id",
        "channel-id",
        finalSelection,
        0,
      ),
    ).resolves.toEqual({ selection: null });
    vi.mocked(invoke).mockResolvedValue({ selection: finalSelection });
    await expect(
      removeSpaceAttachmentSelectionFile("space-id", "channel-id", finalSelection, 0),
    ).rejects.toThrow(/final response/u);
  });

  it("accepts ContentFileName whitespace and exact 255-byte bound", async () => {
    const contentFileNameBytes = 255;
    const selection = {
      selectionToken: `${"B".repeat(42)}A`,
      files: [
        { fileName: " leading space.txt", sizeBytes: "1" },
        { fileName: "a".repeat(contentFileNameBytes), sizeBytes: "2" },
      ],
      expiresAtMs: "1",
      generation: 0,
    };
    vi.mocked(invoke).mockResolvedValue(selection);
    await expect(
      pickSpaceAttachments("space-id", "channel-id"),
    ).resolves.toEqual(selection);
  });

  it.each([
    ["extra selection key", { extra: true }],
    ["noncanonical token", { selectionToken: `${"B".repeat(42)}B` }],
    ["zero token", { selectionToken: "A".repeat(43) }],
    ["empty files", { files: [] }],
    [
      "too many files",
      { files: Array.from({ length: 9 }, () => ({ fileName: "a", sizeBytes: "1" })) },
    ],
    ["file extra key", { files: [{ fileName: "a", sizeBytes: "1", extra: true }] }],
    ["empty file name", { files: [{ fileName: "", sizeBytes: "1" }] }],
    ["oversized file name", { files: [{ fileName: "a".repeat(256), sizeBytes: "1" }] }],
    ["oversized UTF-8 file name", { files: [{ fileName: "é".repeat(128), sizeBytes: "1" }] }],
    ["noncanonical size", { files: [{ fileName: "a", sizeBytes: "01" }] }],
    ["oversized size", { files: [{ fileName: "a", sizeBytes: "18446744073709551616" }] }],
    ["noncanonical expiry", { expiresAtMs: "01" }],
    ["oversized expiry", { expiresAtMs: "18446744073709551616" }],
    ["negative generation", { generation: -1 }],
    ["fractional generation", { generation: 0.5 }],
    ["oversized generation", { generation: 4_294_967_296 }],
  ])("rejects hostile Space attachment selection response: %s", async (_label, change) => {
    const selection = {
      selectionToken: `${"B".repeat(42)}A`,
      files: [{ fileName: "notes.txt", sizeBytes: "42" }],
      expiresAtMs: "18446744073709551615",
      generation: 0,
      ...change,
    };
    vi.mocked(invoke).mockResolvedValue(selection);
    await expect(pickSpaceAttachments("space-id", "channel-id")).rejects.toThrow(
      /Space attachment selection/u,
    );
  });

  it.each([
    ["bad token", { selectionToken: "opaque-selection" }, 0],
    ["huge token", { selectionToken: "A".repeat(1_000_000) }, 0],
    ["noncanonical token", { selectionToken: `${"B".repeat(42)}B` }, 0],
    ["zero token", { selectionToken: "A".repeat(43) }, 0],
    ["negative index", {}, -1],
    ["oversized index", {}, 4_294_967_296],
    ["out of range index", {}, 2],
    ["negative generation", { generation: -1 }, 0],
    ["fractional generation", { generation: 0.5 }, 0],
    ["oversized generation", { generation: 4_294_967_296 }, 0],
    ["nonfinal max generation", { generation: 4_294_967_295 }, 0],
  ])(
    "rejects invalid remove-file request before invoke: %s",
    async (_label, selectionChange, index) => {
      const selection = {
        selectionToken: `${"B".repeat(42)}A`,
        files: [
          { fileName: "a", sizeBytes: "1" },
          { fileName: "b", sizeBytes: "2" },
        ],
        expiresAtMs: "3",
        generation: 0,
        ...selectionChange,
      };
      expect(() =>
        removeSpaceAttachmentSelectionFile(
          "space-id",
          "channel-id",
          selection,
          index,
        ),
      ).toThrow();
      expect(invoke).not.toHaveBeenCalled();
    },
  );

  it("rejects malformed and request-mismatched remove-file responses", async () => {
    const original = {
      selectionToken: `${"B".repeat(42)}A`,
      files: [
        { fileName: "a", sizeBytes: "1" },
        { fileName: "b", sizeBytes: "2" },
      ],
      expiresAtMs: "3",
      generation: 0,
    };
    const validNext = {
      selectionToken: original.selectionToken,
      files: [{ fileName: "b", sizeBytes: "2" }],
      expiresAtMs: "3",
      generation: 1,
    };
    for (const response of [
      [],
      { selection: null, extra: true },
      {},
      { selection: false },
      { selection: null },
      { selection: { ...validNext, selectionToken: `${"C".repeat(42)}A` } },
      { selection: { ...validNext, generation: 2 } },
      { selection: { ...validNext, expiresAtMs: "4" } },
      { selection: { ...validNext, files: original.files.slice(0, 1) } },
    ]) {
      vi.mocked(invoke).mockResolvedValue(response);
      await expect(
        removeSpaceAttachmentSelectionFile("space-id", "channel-id", original, 0),
      ).rejects.toThrow();
    }
  });

  it("copies the remove-file snapshot before invoke", async () => {
    const original = {
      selectionToken: `${"B".repeat(42)}A`,
      files: [
        { fileName: "a", sizeBytes: "1" },
        { fileName: "b", sizeBytes: "2" },
      ],
      expiresAtMs: "3",
      generation: 0,
    };
    let settle!: (value: unknown) => void;
    vi.mocked(invoke).mockImplementation(
      () => new Promise((resolve) => { settle = resolve; }),
    );
    const pending = removeSpaceAttachmentSelectionFile(
      "space-id",
      "channel-id",
      original,
      0,
    );
    original.files[1] = { fileName: "mutated", sizeBytes: "9" };
    original.generation = 9;
    settle({
      selection: {
        selectionToken: `${"B".repeat(42)}A`,
        files: [{ fileName: "b", sizeBytes: "2" }],
        expiresAtMs: "3",
        generation: 1,
      },
    });
    await expect(pending).resolves.toEqual({
      selection: {
        selectionToken: `${"B".repeat(42)}A`,
        files: [{ fileName: "b", sizeBytes: "2" }],
        expiresAtMs: "3",
        generation: 1,
      },
    });
  });

  it("reads the exact Space attachment state projection", async () => {
    const attachmentState = {
      roomId: "room-id",
      attachmentId: "attachment-id",
      status: "remote",
      descriptorCommitment: "AAECAwQFBgcICQ==",
      contentId: "AAECAwQFBgcICQ==",
      ciphertextBlobHash: "AAECAwQFBgcICQ==",
      ciphertextBytes: "18446744073709551615",
      providerClaims: [
        { providerAccountId: "9".repeat(64), available: true, generation: 3 },
      ],
      servingEligible: false,
      candidateGrants: 0,
    } satisfies SpaceAttachmentStateResponse;
    vi.mocked(invoke).mockResolvedValue(attachmentState);

    expect(await getSpaceAttachmentState("room-id", "attachment-id")).toEqual(
      attachmentState,
    );
    expect(invoke).toHaveBeenLastCalledWith("get_space_attachment_state", {
      roomId: "room-id",
      attachmentId: "attachment-id",
    });
  });

  it("awaits Space attachment ciphertext fetch completion", async () => {
    const fetched = {
      roomId: "room-id",
      attachmentId: "attachment-id",
      completedLocally: false,
      ciphertextBytes: "18446744073709551615",
      providerAttempts: 2,
      getRequests: 1,
    } satisfies FetchSpaceAttachmentResponse;
    vi.mocked(invoke).mockResolvedValue(fetched);

    expect(await fetchSpaceAttachment("room-id", "attachment-id")).toEqual(
      fetched,
    );
    expect(invoke).toHaveBeenLastCalledWith("fetch_space_attachment", {
      roomId: "room-id",
      attachmentId: "attachment-id",
    });
  });

  it("exports Space attachments with metadata only and never a path", async () => {
    const cancelled = {
      cancelled: true,
      fileName: null,
      mediaType: null,
      plaintextBytes: null,
    } satisfies ExportSpaceAttachmentResponse;
    const exported = {
      cancelled: false,
      fileName: "notes.txt",
      mediaType: "text/plain",
      plaintextBytes: "18446744073709551615",
    } satisfies ExportSpaceAttachmentResponse;
    vi.mocked(invoke)
      .mockResolvedValueOnce(cancelled)
      .mockResolvedValueOnce(exported);

    expect(await exportSpaceAttachment("room-id", "attachment-id")).toEqual(
      cancelled,
    );
    expect(invoke).toHaveBeenNthCalledWith(1, "export_space_attachment", {
      roomId: "room-id",
      attachmentId: "attachment-id",
    });
    expect(await exportSpaceAttachment("room-id", "attachment-id")).toEqual(
      exported,
    );
    expect(invoke).toHaveBeenNthCalledWith(2, "export_space_attachment", {
      roomId: "room-id",
      attachmentId: "attachment-id",
    });
  });

  it("marks the authoritative visible Space message with its exact revision", async () => {
    const marked = {
      spaceId: "space-id",
      channelId: "channel-id",
      messageId: "message-id",
      roomRevision: "18446744073709551615",
      write: "updated",
    } satisfies MarkSpaceChannelReadResponse;
    vi.mocked(invoke).mockResolvedValue(marked);

    expect(
      await markSpaceChannelRead(
        "space-id",
        "channel-id",
        "message-id",
        "18446744073709551615",
      ),
    ).toEqual(marked);
    expect(invoke).toHaveBeenLastCalledWith("mark_space_channel_read", {
      spaceId: "space-id",
      channelId: "channel-id",
      messageId: "message-id",
      expectedRoomRevision: "18446744073709551615",
    });
  });

  it.each<SpaceMessageAction>([
    {
      kind: "edit",
      text: "edited",
      mentionedAccountIds: ["1".repeat(64)],
    },
    { kind: "delete" },
    { kind: "add_reaction", reaction: "stone" },
    { kind: "remove_reaction", reaction: "stone" },
    { kind: "pin" },
    { kind: "unpin" },
  ])(
    "applies Space message action $kind with exact revision",
    async (action) => {
      const applied = {
        spaceId: "space-id",
        channelId: "channel-id",
        messageId: "message-id",
        operationId: "operation-id",
        roomRevision: "18446744073709551615",
        write: "inserted",
        outboxWrite: "enqueued",
        durabilityState: "pending",
      } satisfies SpaceMessageActionResponse;
      vi.mocked(invoke).mockResolvedValue(applied);

      await expect(
        applySpaceMessageAction(
          "space-id",
          "channel-id",
          "message-id",
          aboveSafeInteger,
          action,
        ),
      ).resolves.toEqual(applied);
      expect(invoke).toHaveBeenLastCalledWith("apply_space_message_action", {
        spaceId: "space-id",
        channelId: "channel-id",
        messageId: "message-id",
        expectedRoomRevision: aboveSafeInteger,
        action,
      });
    },
  );

  it("preserves nullable no-change Space message action outcome", async () => {
    const unchanged = {
      spaceId: "space-id",
      channelId: "channel-id",
      messageId: "message-id",
      operationId: null,
      roomRevision: aboveSafeInteger,
      write: "no_change",
      outboxWrite: null,
      durabilityState: null,
    } satisfies SpaceMessageActionResponse;
    vi.mocked(invoke).mockResolvedValue(unchanged);

    await expect(
      applySpaceMessageAction(
        "space-id",
        "channel-id",
        "message-id",
        aboveSafeInteger,
        { kind: "pin" },
      ),
    ).resolves.toEqual(unchanged);
  });
});
