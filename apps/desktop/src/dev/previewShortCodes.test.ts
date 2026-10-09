import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  buildPreviewWorld,
  createDirectMessageBackend,
  createScopedBackend,
  previewIds,
  type DirectMessageDeliveryMock,
  type PreviewHost,
} from "../../e2e/preview/index.mjs";
import { commandErrorCode, sendDirectMessage, type ActivityItemSnapshot } from "../bridge/backend";
import { scopedCancelInvite } from "../bridge/scopedInvitesBridge";
import {
  createSpaceShortCode,
  currentFriendShortCode,
  friendShortCode,
  rotateFriendShortCode,
  revokeSpaceShortCode,
  spaceShortCodes,
} from "../bridge/shortCodesBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

// The preview's short-code commands (e2e/preview/short-code-backend.mjs) and the DM it sends for an
// invite (dm-backend.mjs's `send_direct_message`), through the same bridge functions the invite
// dialog calls, so the mocks answer in the shape the strict parsers accept.

const LOCAL = previewIds.localAccountId;
const HUB_DEV = previewIds.space("hub-dev");
const ISTANBUL = previewIds.space("istanbul");
const AIKO = previewIds.account("aiko");
const MERT = previewIds.account("mert");

function host(): PreviewHost {
  return {
    emit: () => undefined,
    revision: () => 12,
    accountId: () => LOCAL,
    deviceId: () => previewIds.localDeviceId,
  };
}

function installScoped() {
  const backend = createScopedBackend(buildPreviewWorld("default"), host());
  vi.mocked(invoke).mockImplementation((command, args) => backend.invoke(command, args));
  return backend;
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("the preview's local friend code", () => {
  it("answers the account-bound local peek and keeps explicit creation and rotation coherent", async () => {
    installScoped();
    await expect(currentFriendShortCode(LOCAL)).resolves.toEqual({ accountId: LOCAL, code: "4XH2K-9MQ7R" });
    await expect(friendShortCode()).resolves.toEqual({ code: "4XH2K-9MQ7R" });
    await expect(rotateFriendShortCode()).resolves.toEqual({ code: "9ZZZZ-00000" });
    await expect(currentFriendShortCode(LOCAL)).resolves.toEqual({ accountId: LOCAL, code: "9ZZZZ-00000" });
  });
});

describe("the preview's Space codes", () => {
  it("makes a join-link code for a Space that allows links, lists it and revokes it", async () => {
    installScoped();
    const code = await createSpaceShortCode(HUB_DEV);
    expect(code.spaceId).toBe(HUB_DEV);
    expect(code.inviteOperationId).toBeNull();
    expect(code.expiresAtMs).toBeGreaterThan(Date.now());
    expect((await spaceShortCodes(HUB_DEV)).map((entry) => entry.code)).toEqual([code.code]);
    expect(await revokeSpaceShortCode(code.code)).toBe(true);
    expect(await spaceShortCodes(HUB_DEV)).toEqual([]);
    expect(await revokeSpaceShortCode(code.code)).toBe(false);
  });

  it("refuses a join-link code where the Space is Invite only", async () => {
    installScoped();
    await expect(createSpaceShortCode(ISTANBUL)).rejects.toMatchObject({ code: "scoped_rejected" });
  });

  it("makes a code for one person's invite, listed with that invite", async () => {
    installScoped();
    const code = await createSpaceShortCode(HUB_DEV, AIKO);
    expect(code.inviteOperationId).not.toBeNull();
    const listed = await spaceShortCodes(HUB_DEV);
    expect(listed).toEqual([code]);
  });

  it("forgets the code of an invite that is cancelled, as the backend does", async () => {
    installScoped();
    const code = await createSpaceShortCode(HUB_DEV, AIKO);
    const other = await createSpaceShortCode(HUB_DEV);
    await scopedCancelInvite(HUB_DEV, code.inviteOperationId ?? "");
    expect((await spaceShortCodes(HUB_DEV)).map((entry) => entry.code)).toEqual([other.code]);
  });

  it("refuses a code for someone already in the Space", async () => {
    installScoped();
    const yusuf = previewIds.account("yusuf");
    await expect(createSpaceShortCode(HUB_DEV, yusuf)).rejects.toMatchObject({
      code: "scoped_rejected",
    });
  });

  it("stops at eight live codes for a Space, in the code list's own words", async () => {
    installScoped();
    for (let index = 0; index < 8; index += 1) await createSpaceShortCode(HUB_DEV, AIKO);
    const error = await createSpaceShortCode(HUB_DEV, AIKO).catch((failure: unknown) => failure);
    expect(commandErrorCode(error)).toBe("space_codes_full");
  });

  it("makes each code its own, in Crockford base32", async () => {
    installScoped();
    const codes = new Set<string>();
    for (let index = 0; index < 5; index += 1) codes.add((await createSpaceShortCode(HUB_DEV, AIKO)).code);
    expect(codes.size).toBe(5);
    for (const code of codes) expect(code).toMatch(/^[0-9A-HJKMNP-TV-Z]{5}-[0-9A-HJKMNP-TV-Z]{5}$/u);
  });
});

describe("the preview's direct message for an invite", () => {
  function install() {
    const scheduled: (() => void)[] = [];
    const published: ActivityItemSnapshot[][] = [];
    const mock: DirectMessageDeliveryMock = {
      setActivity: (items) => {
        published.push([...items]);
      },
      emitStateChanged: () => undefined,
    };
    const dm = createDirectMessageBackend(
      buildPreviewWorld("default"),
      { ...host(), schedule: (callback) => scheduled.push(callback) },
      mock,
    );
    vi.mocked(invoke).mockImplementation((command, args) => dm.invoke(command, args));
    return {
      run: () => {
        for (const callback of scheduled.splice(0)) callback();
      },
      entryFor: (peer: string) => published.at(-1)?.find((item) => item.peerAccountId === peer),
    };
  }

  it("queues it in the outbox and steps it to received when the friend is reachable", async () => {
    const { run, entryFor } = install();
    const response = await sendDirectMessage(AIKO, "hubinvite1:abc");
    expect(response.peerAccountId).toBe(AIKO);
    expect(response.receiptVerified).toBe(false);
    expect(entryFor(AIKO)?.state).toBe("pending");
    run();
    expect(entryFor(AIKO)?.state).toBe("received");
  });

  it("leaves it retrying for a friend who is away: queued, never received", async () => {
    const { run, entryFor } = install();
    const response = await sendDirectMessage(MERT, "hubinvite1:abc");
    expect(response.deliveryPath).toBe("deferred");
    expect(response.outboxPending).toBe(true);
    expect(entryFor(MERT)?.state).toBe("retrying");
    run();
    expect(entryFor(MERT)?.state).toBe("retrying");
  });
});
