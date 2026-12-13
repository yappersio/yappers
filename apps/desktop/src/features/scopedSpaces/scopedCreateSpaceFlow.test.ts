import { beforeEach, describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";

import { encodePhoto, type PhotoEncoder } from "../../shared/ui/photo/photoEncoding";
import { edgeCanvasJpeg, edgeCanvasJpegStripped, jpegPassesAllowList } from "../../test/roomImageFixtures";

import { setScopedSpaceAvatarAction } from "./scopedAvatarActions";
import {
  attemptCreateSpace,
  CREATE_SPACE_START,
  createSpaceReducer,
  SCOPED_ADMISSIONS,
  spaceIconChoice,
  spaceNameError,
  type CreateSpaceAction,
  type CreateSpaceProgress,
  type CreateSpaceState,
  type SpaceIconChoice,
} from "./scopedCreateSpaceFlow";
import { createScopedSpaceAction } from "./scopedSpaceActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { spaceIconSpec } from "./spaceIconPhoto";

vi.mock("./scopedSpaceActions", () => ({ createScopedSpaceAction: vi.fn() }));
vi.mock("./scopedAvatarActions", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./scopedAvatarActions")>()),
  setScopedSpaceAvatarAction: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const TEXT = enCatalog.scopedSpaces;
const FORM = enCatalog.createForms;
const create = vi.mocked(createScopedSpaceAction);
const setAvatar = vi.mocked(setScopedSpaceAvatarAction);

const ICON: SpaceIconChoice = {
  file: new File([Uint8Array.of(1, 2, 3)], "icon.png", { type: "image/png" }),
  avatarBase64: "AQID",
};

function stateAfter(actions: CreateSpaceAction[], from: CreateSpaceState = CREATE_SPACE_START) {
  return actions.reduce(createSpaceReducer, from);
}

/** The form with `name` typed and the given choices made. */
function filled(overrides: Partial<CreateSpaceState> = {}): CreateSpaceState {
  return { ...CREATE_SPACE_START, name: "  Sunday Hikes ", ...overrides };
}

beforeEach(() => {
  create.mockReset().mockResolvedValue({
    ok: true,
    spaceId: SPACE_ID,
    defaultChannelsErrorCode: null,
  });
  setAvatar.mockReset().mockResolvedValue({ ok: true });
});

describe("spaceNameError", () => {
  it("asks for a name", () => {
    expect(spaceNameError("", enCatalog)).toBe(TEXT.spaceNameRequired);
    expect(spaceNameError("   ", enCatalog)).toBe(TEXT.spaceNameRequired);
    expect(spaceNameError("Hikes", enCatalog)).toBeNull();
  });

  it("counts the name in the bytes the wire limits, not in letters", () => {
    expect(spaceNameError("a".repeat(128), enCatalog)).toBeNull();
    expect(spaceNameError("a".repeat(129), enCatalog)).toBe(FORM.nameTooLong);
    // Two bytes each: 64 fit, 65 do not.
    expect(spaceNameError("ş".repeat(64), trCatalog)).toBeNull();
    expect(spaceNameError("ş".repeat(65), trCatalog)).toBe(trCatalog.createForms.nameTooLong);
  });
});

describe("the form's steps", () => {
  it("offers Invite only first, and starts every opening on Ask to join and nothing else", () => {
    expect(SCOPED_ADMISSIONS).toEqual(["invite_only", "approval", "open"]);
    const edited = stateAfter([
      { kind: "name", value: "Hikes" },
      { kind: "admission", value: "open" },
      { kind: "icon", icon: ICON },
    ]);
    expect(edited).toMatchObject({ name: "Hikes", admission: "open", icon: ICON });
    expect(stateAfter([{ kind: "open" }], edited)).toEqual(CREATE_SPACE_START);
    expect(CREATE_SPACE_START.admission).toBe("approval");
  });

  it("clears a field's error once that field changes", () => {
    const failed = stateAfter([{ kind: "nameError", message: "No." }]);
    expect(stateAfter([{ kind: "name", value: "H" }], failed).nameError).toBeNull();
    // The icon failed to save after the Space was made; choosing another, or none, clears it.
    const owed: CreateSpaceProgress = { spaceId: SPACE_ID, iconSet: false };
    const failedIcon = stateAfter(
      [{ kind: "created", progress: owed, iconError: "Big." }],
      filled({ icon: ICON }),
    );
    expect(failedIcon.iconError).toBe("Big.");
    expect(stateAfter([{ kind: "icon", icon: ICON }], failedIcon).iconError).toBeNull();
    expect(stateAfter([{ kind: "iconRemoved" }], failedIcon).iconError).toBeNull();
  });

  const progress: CreateSpaceProgress = { spaceId: SPACE_ID, iconSet: false };

  it("locks the name once the Space exists, and shows what its steps left owed", () => {
    const state = stateAfter(
      [
        { kind: "created", progress, iconError: "Icon." },
        { kind: "name", value: "Other" },
      ],
      filled({ icon: ICON, nameError: "Old." }),
    );
    expect(state).toMatchObject({
      name: "  Sunday Hikes ",
      created: progress,
      nameError: null,
      iconError: "Icon.",
    });
  });

  it("locks the policy after creation while retrying an icon", () => {
    const made = stateAfter([{ kind: "created", progress, iconError: "Icon." }]);
    expect(stateAfter([{ kind: "admission", value: "open" }], made)).toBe(made);
  });

  it("swaps or drops an icon that failed to save, but keeps one that is set", () => {
    const failed = stateAfter(
      [{ kind: "created", progress, iconError: "Icon." }],
      filled({ icon: ICON }),
    );
    expect(stateAfter([{ kind: "iconRemoved" }], failed)).toMatchObject({
      icon: null,
      iconError: null,
    });
    const set = stateAfter(
      [{ kind: "created", progress: { ...progress, iconSet: true }, iconError: null }],
      filled({ icon: ICON }),
    );
    expect(stateAfter([{ kind: "iconRemoved" }], set).icon).toBe(ICON);
    const other: SpaceIconChoice = { ...ICON, avatarBase64: "AQIE" };
    expect(stateAfter([{ kind: "icon", icon: other }], set).icon).toBe(ICON);
  });
});

describe("attemptCreateSpace", () => {
  it("sends nothing for a name that is empty or too long", async () => {
    await expect(attemptCreateSpace(filled({ name: "  " }), enCatalog)).resolves.toEqual({
      kind: "nameError",
      message: TEXT.spaceNameRequired,
    });
    await expect(attemptCreateSpace(filled({ name: "x".repeat(129) }), enCatalog)).resolves.toEqual({
      kind: "nameError",
      message: FORM.nameTooLong,
    });
    expect(create).not.toHaveBeenCalled();
  });

  it("makes the Space from the trimmed name and, on the default admission, calls no policy or icon command", async () => {
    const attempt = await attemptCreateSpace(filled(), enCatalog);

    expect(create).toHaveBeenCalledTimes(1);
    expect(create).toHaveBeenCalledWith(scopedSpaceQueryStore, "Sunday Hikes", "approval");
    expect(setAvatar).not.toHaveBeenCalled();
    expect(attempt).toEqual({
      kind: "created",
      progress: { spaceId: SPACE_ID, iconSet: false },
      defaultChannelsErrorCode: null,
      iconError: null,
    });
  });

  it.each(SCOPED_ADMISSIONS)("creates the Space with %s in a single call", async (admission) => {
    const attempt = await attemptCreateSpace(filled({ admission }), enCatalog);
    expect(create).toHaveBeenCalledExactlyOnceWith(scopedSpaceQueryStore, "Sunday Hikes", admission);
    expect(attempt.kind).toBe("created");
  });

  it("sets the icon after the policy, through the Space settings' own avatar action", async () => {
    const attempt = await attemptCreateSpace(filled({ admission: "open", icon: ICON }), enCatalog);

    expect(setAvatar).toHaveBeenCalledTimes(1);
    expect(setAvatar).toHaveBeenCalledWith(scopedSpaceQueryStore, SPACE_ID, "AQID");
    expect(attempt).toMatchObject({
      progress: { iconSet: true },
      iconError: null,
    });
  });

  it("sets the icon on the default admission too, without a policy command", async () => {
    await attemptCreateSpace(filled({ icon: ICON }), enCatalog);
    expect(setAvatar).toHaveBeenCalledWith(scopedSpaceQueryStore, SPACE_ID, "AQID");
  });

  it("makes no Space and no follow-up when the Space cannot be made", async () => {
    create.mockResolvedValue({ ok: false, errorCode: "scoped_storage_unavailable" });
    await expect(
      attemptCreateSpace(filled({ admission: "open", icon: ICON }), enCatalog),
    ).resolves.toEqual({ kind: "failed", message: TEXT.errorMessage("scoped_storage_unavailable") });
    expect(setAvatar).not.toHaveBeenCalled();
  });

  it("reports why the first channels are missing, once, and still goes on", async () => {
    create.mockResolvedValue({ ok: true, spaceId: SPACE_ID, defaultChannelsErrorCode: "scoped_internal" });
    const first = await attemptCreateSpace(filled({ admission: "invite_only" }), enCatalog);
    expect(first).toMatchObject({
      kind: "created",
      defaultChannelsErrorCode: "scoped_internal",
    });
    // The next press has the Space already: it neither makes one nor reports the channels again.
    const again = await attemptCreateSpace(
      filled({ admission: "open", created: first.kind === "created" ? first.progress : null }),
      enCatalog,
    );
    expect(create).toHaveBeenCalledTimes(1);
    expect(again).toMatchObject({ kind: "created", defaultChannelsErrorCode: null });
  });

  it("shows a failed icon at the icon field, keeping the admission that was set", async () => {
    setAvatar.mockResolvedValue({ ok: false, errorCode: "scoped_invalid_input" });
    const attempt = await attemptCreateSpace(filled({ admission: "invite_only", icon: ICON }), enCatalog);

    expect(attempt).toEqual({
      kind: "created",
      progress: { spaceId: SPACE_ID, iconSet: false },
      defaultChannelsErrorCode: null,
      iconError: FORM.iconSaveFailed(TEXT.errorMessage("scoped_invalid_input")),
    });
  });

  it("retries the icon without creating the Space again", async () => {
    const created = { spaceId: SPACE_ID, iconSet: false };
    await attemptCreateSpace(filled({ icon: ICON, created }), enCatalog);
    expect(create).not.toHaveBeenCalled();
    expect(setAvatar).toHaveBeenCalledOnce();
  });

  it("does nothing more once every step is done", async () => {
    const done: CreateSpaceProgress = { spaceId: SPACE_ID, iconSet: true };
    const attempt = await attemptCreateSpace(
      filled({ admission: "approval", icon: ICON, created: done }),
      enCatalog,
    );
    expect(create).not.toHaveBeenCalled();
    expect(setAvatar).not.toHaveBeenCalled();
    expect(attempt).toMatchObject({ kind: "created", iconError: null });
  });
});

describe("spaceIconChoice", () => {
  it("keeps the crop dialog's PNG or JPEG as a file to preview and the upload encoding", async () => {
    const bytes = Uint8Array.of(1, 2, 3);
    const png = spaceIconChoice({ bytes, mediaType: "image/png", side: 256 });
    expect(png).toMatchObject({ avatarBase64: "AQID" });
    expect(png?.file.name).toBe("icon.png");
    expect(png?.file.type).toBe("image/png");
    expect(new Uint8Array((await png?.file.arrayBuffer()) ?? new ArrayBuffer(0))).toEqual(bytes);
    expect(spaceIconChoice({ bytes, mediaType: "image/jpeg", side: 256 })?.file.name).toBe("icon.jpg");
  });

  it("refuses what the backend would: a WebP, and a picture over 512 KiB", () => {
    expect(spaceIconChoice({ bytes: Uint8Array.of(1), mediaType: "image/webp", side: 64 })).toBeNull();
    expect(
      spaceIconChoice({ bytes: new Uint8Array(512 * 1024 + 1), mediaType: "image/jpeg", side: 512 }),
    ).toBeNull();
  });
});

describe("a Space icon the webview's canvas encoded (owner bug 2026-12-04)", () => {
  it("creates the Space with the icon in bytes the backend's allow-list takes", async () => {
    const raw = edgeCanvasJpeg("a");
    const encoder: PhotoEncoder = { encode: async (_side, type) => new Blob([raw], { type }) };
    const encoded = await encodePhoto(encoder, spaceIconSpec(false), 32);
    expect(encoded.kind).toBe("encoded");
    if (encoded.kind !== "encoded") return;
    const icon = spaceIconChoice(encoded.photo);
    expect(icon).not.toBeNull();

    const attempt = await attemptCreateSpace(filled({ icon }), enCatalog);

    expect(attempt).toMatchObject({ kind: "created", iconError: null, progress: { iconSet: true } });
    expect(setAvatar).toHaveBeenCalledTimes(1);
    const sent = Uint8Array.from(atob(setAvatar.mock.calls[0]![2]), (c) => c.charCodeAt(0));
    expect(jpegPassesAllowList(raw)).toBe(false);
    expect(jpegPassesAllowList(sent)).toBe(true);
    expect(sent).toEqual(edgeCanvasJpegStripped("a"));
  });
});
