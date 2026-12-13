// The interface sounds of the Space actions (test round 1, T47): each success plays its cue once,
// on the success path only; a refusal plays none. `uiSound` is replaced at the module boundary.

import { beforeEach, describe, expect, it, vi } from "vitest";

import { uiSound } from "../../app/sounds/uiSounds";
import type { SpaceAttachmentSelection } from "../../bridge/backend";
import { scopedSendAttachments } from "../../bridge/scopedAttachmentsBridge";
import { scopedExportAttachment, scopedFetchAttachment } from "../../bridge/scopedAttachmentsBridge";
import { scopedArchiveCategory, scopedCreateCategory } from "../../bridge/scopedCategoriesBridge";
import { scopedCreateInviteLink } from "../../bridge/scopedInvitesBridge";
import { scopedChannelMessages, scopedDeleteMessage, scopedSetReaction } from "../../bridge/scopedMessagesBridge";
import { scopedDefineRole, scopedDeleteRole, scopedSpaceRoles } from "../../bridge/scopedRolesBridge";
import {
  scopedCreateChannel,
  scopedCreateSpace,
  scopedDeleteChannel,
  scopedDeleteSpace,
  scopedListSpaces,
  scopedRenameSpace,
  scopedSpaceChannels,
  scopedSpaceMembersPage,
} from "../../bridge/scopedSpacesBridge";

import { archiveScopedCategoryAction, createScopedCategoryAction } from "./scopedCategoryActions";
import { createScopedInviteAction } from "./scopedMemberActions";
import { setScopedReactionAction } from "./scopedReactionActions";
import { defineScopedRoleAction, deleteScopedRoleAction } from "./scopedRoleActions";
import {
  downloadScopedAttachment,
  saveScopedAttachment,
} from "./scopedAttachmentReceiveActions";
import { sendScopedAttachmentsAction } from "./scopedAttachmentActions";
import { createScopedChannelAction, createScopedSpaceAction, deleteScopedMessageAction } from "./scopedSpaceActions";
import {
  deleteScopedChannelAction,
  deleteScopedSpaceAction,
  renameScopedSpaceAction,
} from "./scopedSpaceManageActions";
import { createScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

vi.mock("../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));
vi.mock("../../bridge/scopedAttachmentsBridge", () => ({
  SCOPED_FETCH_CANCELLED_CODE: "attachment_fetch_cancelled",
  scopedSendAttachments: vi.fn(),
  scopedFetchAttachment: vi.fn(),
  scopedExportAttachment: vi.fn(),
}));
vi.mock("../../bridge/scopedCategoriesBridge", () => ({
  scopedCreateCategory: vi.fn(),
  scopedArchiveCategory: vi.fn(),
}));
vi.mock("../../bridge/scopedInvitesBridge", () => ({ scopedCreateInviteLink: vi.fn() }));
vi.mock("../../bridge/scopedMessagesBridge", () => ({
  scopedChannelMessages: vi.fn(),
  scopedDeleteMessage: vi.fn(),
  scopedSetReaction: vi.fn(),
}));
vi.mock("../../bridge/scopedRolesBridge", () => ({
  scopedDefineRole: vi.fn(),
  scopedDeleteRole: vi.fn(),
  scopedSpaceRoles: vi.fn(),
}));
vi.mock("../../bridge/scopedSpacesBridge", () => ({
  scopedCreateChannel: vi.fn(),
  scopedCreateSpace: vi.fn(),
  scopedDeleteChannel: vi.fn(),
  scopedDeleteSpace: vi.fn(),
  scopedListSpaces: vi.fn(),
  scopedRenameSpace: vi.fn(),
  scopedSpaceChannels: vi.fn(),
  scopedSpaceMembersPage: vi.fn(),
}));
// The real backend module also keeps the picker commands the attachment actions import.
vi.mock("../../bridge/backend", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bridge/backend")>()),
  pickSpaceAttachments: vi.fn(),
  removeSpaceAttachmentSelectionFile: vi.fn(),
  discardSpaceAttachmentSelection: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const MESSAGE_ID = "c".repeat(64);
const ROLE_ID = "d".repeat(64);
const CATEGORY_ID = "e".repeat(64);
const OPERATION = { operationId: "o".repeat(64) };
const REFUSED = { code: "scoped_rejected", message: "no" };

const selection: SpaceAttachmentSelection = {
  selectionToken: "tok-1",
  generation: 1,
  expiresAtMs: "9999999999999",
  files: [{ fileName: "a.txt", sizeBytes: "10" }],
};

beforeEach(() => {
  vi.mocked(uiSound).mockClear();
  vi.mocked(scopedChannelMessages).mockReset().mockResolvedValue({ messages: [], nextCursor: null });
  vi.mocked(scopedListSpaces).mockReset().mockResolvedValue({ spaces: [], syncing: [] });
  vi.mocked(scopedSpaceChannels).mockReset().mockResolvedValue({ channels: [], categories: [] });
  vi.mocked(scopedSpaceMembersPage).mockReset().mockResolvedValue({ members: [], next: null, total: 1 } as never);
  vi.mocked(scopedSpaceRoles).mockReset().mockResolvedValue({ roles: [] } as never);
  for (const command of [
    scopedArchiveCategory,
    scopedCreateCategory,
    scopedCreateChannel,
    scopedCreateInviteLink,
    scopedCreateSpace,
    scopedDefineRole,
    scopedDeleteChannel,
    scopedDeleteMessage,
    scopedDeleteRole,
    scopedDeleteSpace,
    scopedExportAttachment,
    scopedFetchAttachment,
    scopedRenameSpace,
    scopedSendAttachments,
    scopedSetReaction,
  ]) {
    vi.mocked(command).mockReset();
  }
});

const heard = () => vi.mocked(uiSound).mock.calls.map((call) => call[0]);

describe("reactions", () => {
  it("are heard added and removed, once the backend has taken them", async () => {
    vi.mocked(scopedSetReaction).mockResolvedValue(OPERATION);
    const store = createScopedSpaceQueryStore();
    await setScopedReactionAction(store, SPACE_ID, CHANNEL_ID, MESSAGE_ID, "x", true);
    await setScopedReactionAction(store, SPACE_ID, CHANNEL_ID, MESSAGE_ID, "x", false);
    expect(heard()).toEqual(["reactionAdd", "reactionRemove"]);
  });

  it("are silent when the backend refuses them", async () => {
    vi.mocked(scopedSetReaction).mockRejectedValue(REFUSED);
    const result = await setScopedReactionAction(createScopedSpaceQueryStore(), SPACE_ID, CHANNEL_ID, MESSAGE_ID, "x", true);
    expect(result.ok).toBe(false);
    expect(heard()).toEqual([]);
  });
});

describe("creating", () => {
  it("a Space, a channel, a category, a role and an invite are each heard as created", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedCreateSpace).mockResolvedValue({
      spaceId: SPACE_ID,
      genesisOperationId: "g".repeat(64),
      defaultChannelsErrorCode: null,
    });
    vi.mocked(scopedCreateChannel).mockResolvedValue({ channelId: CHANNEL_ID });
    vi.mocked(scopedCreateCategory).mockResolvedValue({ categoryId: CATEGORY_ID } as never);
    vi.mocked(scopedDefineRole).mockResolvedValue({ roleId: ROLE_ID });
    vi.mocked(scopedCreateInviteLink).mockResolvedValue({
      linkText: "hub://invite",
      inviteOperationId: "i".repeat(64),
    } as never);

    expect((await createScopedSpaceAction(store, "Tokyo", "approval")).ok).toBe(true);
    expect(heard()).toEqual(["created"]);
    expect((await createScopedChannelAction(store, SPACE_ID, "general", { kind: "open" }, "text", null)).ok).toBe(true);
    expect((await createScopedCategoryAction(store, SPACE_ID, "Trips")).ok).toBe(true);
    expect((await defineScopedRoleAction(store, SPACE_ID, "Mods", [], { color: null, badge: null, hoist: false })).ok).toBe(true);
    expect((await createScopedInviteAction(SPACE_ID, "f".repeat(64))).ok).toBe(true);
    expect(heard()).toEqual(["created", "created", "created", "created", "created"]);
  });

  it("is silent when the backend refuses", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedCreateSpace).mockRejectedValue(REFUSED);
    vi.mocked(scopedCreateChannel).mockRejectedValue(REFUSED);
    vi.mocked(scopedCreateCategory).mockRejectedValue(REFUSED);
    vi.mocked(scopedDefineRole).mockRejectedValue(REFUSED);
    vi.mocked(scopedCreateInviteLink).mockRejectedValue(REFUSED);
    await createScopedSpaceAction(store, "Tokyo", "approval");
    await createScopedChannelAction(store, SPACE_ID, "general", { kind: "open" }, "text", null);
    await createScopedCategoryAction(store, SPACE_ID, "Trips");
    await defineScopedRoleAction(store, SPACE_ID, "Mods", [], { color: null, badge: null, hoist: false });
    await createScopedInviteAction(SPACE_ID, "f".repeat(64));
    expect(heard()).toEqual([]);
  });
});

describe("deleting", () => {
  it("a message, a channel, a Space, a role and a category are each heard as deleted", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedDeleteMessage).mockResolvedValue(OPERATION);
    vi.mocked(scopedDeleteChannel).mockResolvedValue(OPERATION as never);
    vi.mocked(scopedDeleteSpace).mockResolvedValue(OPERATION as never);
    vi.mocked(scopedDeleteRole).mockResolvedValue(OPERATION);
    vi.mocked(scopedArchiveCategory).mockResolvedValue(OPERATION as never);

    await deleteScopedMessageAction(store, SPACE_ID, CHANNEL_ID, MESSAGE_ID);
    await deleteScopedChannelAction(store, SPACE_ID, CHANNEL_ID);
    await deleteScopedSpaceAction(store, SPACE_ID);
    await deleteScopedRoleAction(store, SPACE_ID, ROLE_ID);
    await archiveScopedCategoryAction(store, SPACE_ID, CATEGORY_ID);
    expect(heard()).toEqual(["deleted", "deleted", "deleted", "deleted", "deleted"]);
  });

  it("counts a channel or a Space that is gone already as deleted, and a refusal as nothing", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedDeleteChannel).mockRejectedValue({ code: "scoped_not_found", message: "gone" });
    vi.mocked(scopedDeleteSpace).mockRejectedValue({ code: "scoped_not_found", message: "gone" });
    await deleteScopedChannelAction(store, SPACE_ID, CHANNEL_ID);
    await deleteScopedSpaceAction(store, SPACE_ID);
    expect(heard()).toEqual(["deleted", "deleted"]);

    vi.mocked(uiSound).mockClear();
    vi.mocked(scopedDeleteChannel).mockRejectedValue(REFUSED);
    vi.mocked(scopedDeleteSpace).mockRejectedValue(REFUSED);
    vi.mocked(scopedDeleteMessage).mockRejectedValue(REFUSED);
    vi.mocked(scopedDeleteRole).mockRejectedValue(REFUSED);
    vi.mocked(scopedArchiveCategory).mockRejectedValue(REFUSED);
    await deleteScopedChannelAction(store, SPACE_ID, CHANNEL_ID);
    await deleteScopedSpaceAction(store, SPACE_ID);
    await deleteScopedMessageAction(store, SPACE_ID, CHANNEL_ID, MESSAGE_ID);
    await deleteScopedRoleAction(store, SPACE_ID, ROLE_ID);
    await archiveScopedCategoryAction(store, SPACE_ID, CATEGORY_ID);
    expect(heard()).toEqual([]);
  });
});

describe("a saved Space name", () => {
  it("is heard as a saved setting, and a refusal is not", async () => {
    const store = createScopedSpaceQueryStore();
    vi.mocked(scopedRenameSpace).mockResolvedValue(OPERATION as never);
    await renameScopedSpaceAction(store, SPACE_ID, "Tokyo trip");
    expect(heard()).toEqual(["successToast"]);
    vi.mocked(uiSound).mockClear();
    vi.mocked(scopedRenameSpace).mockRejectedValue(REFUSED);
    await renameScopedSpaceAction(store, SPACE_ID, "Tokyo trip");
    expect(heard()).toEqual([]);
  });
});

describe("files", () => {
  it("are heard when an upload has been sent and a download has arrived", async () => {
    vi.mocked(scopedSendAttachments).mockResolvedValue({ messageId: MESSAGE_ID, operationId: OPERATION.operationId } as never);
    vi.mocked(scopedFetchAttachment).mockResolvedValue({ fetched: true } as never);
    await sendScopedAttachmentsAction(createScopedSpaceQueryStore(), SPACE_ID, CHANNEL_ID, "hi", selection);
    await downloadScopedAttachment(SPACE_ID, CHANNEL_ID, MESSAGE_ID, MESSAGE_ID, "manual", { fileName: "file.txt", mediaType: "text/plain", plaintextBytes: 12 });
    expect(heard()).toEqual(["transferDone", "transferDone"]);
  });

  it("are silent when the transfer fails, and a save to disk leaves its own toast to speak", async () => {
    vi.mocked(scopedSendAttachments).mockRejectedValue(REFUSED);
    vi.mocked(scopedFetchAttachment).mockRejectedValue(REFUSED);
    vi.mocked(scopedExportAttachment).mockResolvedValue({ destination: "C:/Downloads" } as never);
    await sendScopedAttachmentsAction(createScopedSpaceQueryStore(), SPACE_ID, CHANNEL_ID, "hi", selection);
    await downloadScopedAttachment(SPACE_ID, CHANNEL_ID, MESSAGE_ID, MESSAGE_ID, "manual", { fileName: "file.txt", mediaType: "text/plain", plaintextBytes: 12 });
    await saveScopedAttachment(SPACE_ID, CHANNEL_ID, MESSAGE_ID, MESSAGE_ID, { fileName: "file.txt", mediaType: "text/plain", plaintextBytes: 12 });
    expect(heard()).toEqual([]);
  });
});
