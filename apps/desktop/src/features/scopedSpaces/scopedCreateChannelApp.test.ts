import { beforeEach, describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";

import { createChannelAndSetApp, createdChannelOutcome } from "./scopedCreateChannelApp";
import {
  attemptCreateChannel,
  type CreateChannelAttempt,
  type CreateChannelState,
} from "./scopedCreateChannelFlow";

vi.mock("./scopedCreateChannelFlow", () => ({ attemptCreateChannel: vi.fn() }));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const create = vi.mocked(attemptCreateChannel);

const STATE: CreateChannelState = {
  name: "chess",
  channelKind: "app",
  icon: null,
  topic: "",
  slowModeSeconds: 0,
  categoryId: null,
  isPrivate: false,
  chosen: [],
  nameError: null,
  topicError: null,
  createdChannelId: null,
};

const CREATED: CreateChannelAttempt = {
  kind: "created",
  channelId: CHANNEL_ID,
  categoryError: null,
  unsynced: false,
};
const APP = { fileName: "chess.xdc", bytes: Uint8Array.of(80, 75, 5, 6) };

function progress() {
  return { topic: false, slowMode: false, app: false };
}

beforeEach(() => {
  create.mockReset();
  create.mockResolvedValue(CREATED);
});

describe("createChannelAndSetApp", () => {
  it("creates the channel first, then pins the Yapp with the new channel's id", async () => {
    const calls: string[] = [];
    create.mockImplementation(async () => {
      calls.push("create");
      return CREATED;
    });
    const setApp = vi.fn(async () => {
      calls.push("app");
      return "c".repeat(64);
    });

    const attempt = await createChannelAndSetApp(
      STATE,
      SPACE_ID,
      enCatalog,
      false,
      progress(),
      APP,
      setApp,
    );

    expect(calls).toEqual(["create", "app"]);
    expect(setApp).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, "chess.xdc", APP.bytes, { resetState: false });
    expect(attempt).toEqual(CREATED);
  });

  it("pins a .xdc file from this device under its own file name", async () => {
    const setApp = vi.fn(async () => "c".repeat(64));
    const bytes = Uint8Array.of(1, 2, 3);

    await createChannelAndSetApp(STATE, SPACE_ID, enCatalog, false, progress(), {
      fileName: "board.xdc",
      bytes,
    }, setApp);

    expect(setApp).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, "board.xdc", bytes, { resetState: false });
  });

  it("keeps the room when the pin fails, and reports the typed code", async () => {
    const state = progress();
    const setApp = vi.fn(async () => {
      throw { code: "webxdc_not_permitted" };
    });

    const attempt = await createChannelAndSetApp(STATE, SPACE_ID, enCatalog, false, state, APP, setApp);

    expect(attempt).toEqual({ ...CREATED, appErrorCode: "webxdc_not_permitted" });
    expect(state.app).toBe(false);
  });

  it("does not pin twice in one dialog visit", async () => {
    const setApp = vi.fn(async () => "c".repeat(64));
    const state = { ...progress(), app: true };

    await createChannelAndSetApp(STATE, SPACE_ID, enCatalog, false, state, APP, setApp);

    expect(setApp).not.toHaveBeenCalled();
  });

  it("does not pin for a channel that was not made", async () => {
    create.mockResolvedValue({ kind: "failed", message: "No." });
    const setApp = vi.fn(async () => "c".repeat(64));

    const attempt = await createChannelAndSetApp(STATE, SPACE_ID, enCatalog, false, progress(), APP, setApp);

    expect(attempt).toEqual({ kind: "failed", message: "No." });
    expect(setApp).not.toHaveBeenCalled();
  });
});

describe("createdChannelOutcome", () => {
  it("closes and opens the room when nothing else is owed", () => {
    expect(createdChannelOutcome(CREATED as Extract<CreateChannelAttempt, { kind: "created" }>, enCatalog))
      .toEqual({ channelId: CHANNEL_ID, close: true, feedback: null, appFailed: false });
  });

  it("closes while warning about the empty room when only the pin failed", () => {
    const attempt = { ...CREATED, appErrorCode: "webxdc_not_permitted" } as Extract<CreateChannelAttempt, { kind: "created" }>;
    expect(createdChannelOutcome(attempt, enCatalog)).toEqual({
      channelId: CHANNEL_ID,
      close: true,
      feedback: null,
      appFailed: true,
    });
  });

  it("stays for the settings still owed and names the failed pin too", () => {
    const attempt = {
      ...CREATED,
      settingsError: "The topic wasn't saved.",
      appErrorCode: "webxdc_not_permitted",
    } as Extract<CreateChannelAttempt, { kind: "created" }>;
    const outcome = createdChannelOutcome(attempt, enCatalog);
    expect(outcome.close).toBe(false);
    expect(outcome.appFailed).toBe(false);
    expect(outcome.feedback).toContain(enCatalog.createForms.roomAppSetFailedLine);
    expect(outcome.feedback).toContain("The topic wasn't saved.");
  });
});
