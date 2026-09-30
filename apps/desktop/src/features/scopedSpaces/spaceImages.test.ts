import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedSpaceAvatarImageResponse } from "../../bridge/scopedAvatarBridge";
import { DEFAULT_IMAGE_LOADER_OPTIONS } from "../../shared/ui/photo/imageLoader";

import { createSpaceImageLoader, type SpaceImageDeps } from "./spaceImages";

const SPACE_ID = "a".repeat(64);
const OTHER_SPACE = "b".repeat(64);
const OP_1 = "1".repeat(64);
const OP_2 = "2".repeat(64);

function image(base64 = "AQID"): ScopedSpaceAvatarImageResponse {
  return { image: { mediaType: "image/png", pixelWidth: 64, pixelHeight: 64, dataBase64: base64 } };
}

function rig() {
  let urls = 0;
  const calls: string[] = [];
  const created: Blob[] = [];
  const deps = {
    fetchAvatar: vi.fn<SpaceImageDeps["fetchAvatar"]>(async (spaceId) => {
      calls.push(`fetch:${spaceId.slice(0, 1)}`);
      return { fetched: true };
    }),
    avatarImage: vi.fn<SpaceImageDeps["avatarImage"]>(async (spaceId) => {
      calls.push(`image:${spaceId.slice(0, 1)}`);
      return image();
    }),
    createObjectUrl: vi.fn<SpaceImageDeps["createObjectUrl"]>((blob) => {
      urls += 1;
      created.push(blob);
      return `blob:space-${urls}`;
    }),
    revokeObjectUrl: vi.fn<SpaceImageDeps["revokeObjectUrl"]>(),
  } satisfies SpaceImageDeps;
  return { deps, calls, created, loader: createSpaceImageLoader(deps) };
}

/** Lets the loader's promises settle. */
const settle = () => vi.advanceTimersByTimeAsync(0);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("a Space's icon loader", () => {
  it("reads the decrypted image of a Space whose icon this device holds, without fetching", async () => {
    const { loader, calls, created } = rig();
    loader.retain(SPACE_ID, OP_1, { spaceId: SPACE_ID, available: true });
    await settle();
    expect(calls).toEqual(["image:a"]);
    expect(loader.snapshot(SPACE_ID)).toEqual({ status: "ready", url: "blob:space-1" });
    expect(created[0].type).toBe("image/png");
    expect(new Uint8Array(await created[0].arrayBuffer())).toEqual(new Uint8Array([1, 2, 3]));
  });

  it("fetches the ciphertext from a peer first when the Space list says it is not held", async () => {
    const { loader, calls } = rig();
    loader.retain(SPACE_ID, OP_1, { spaceId: SPACE_ID, available: false });
    await settle();
    expect(calls).toEqual(["fetch:a", "image:a"]);
    expect(loader.snapshot(SPACE_ID).status).toBe("ready");
  });

  it("retries a fetch that failed while no peer was reachable, instead of waiting for a new icon", async () => {
    const { loader, deps } = rig();
    deps.fetchAvatar.mockRejectedValueOnce({ code: "scoped_network_unavailable" });
    deps.fetchAvatar.mockRejectedValueOnce({ code: "scoped_not_found" });
    loader.retain(SPACE_ID, OP_1, { spaceId: SPACE_ID, available: false });
    await settle();
    expect(loader.snapshot(SPACE_ID)).toEqual({ status: "failed", url: null });

    await vi.advanceTimersByTimeAsync(DEFAULT_IMAGE_LOADER_OPTIONS.retryDelaysMs[0]);
    expect(deps.fetchAvatar).toHaveBeenCalledTimes(2);
    expect(loader.snapshot(SPACE_ID).status).toBe("failed");

    await vi.advanceTimersByTimeAsync(DEFAULT_IMAGE_LOADER_OPTIONS.retryDelaysMs[1]);
    expect(deps.fetchAvatar).toHaveBeenCalledTimes(3);
    expect(loader.snapshot(SPACE_ID)).toEqual({ status: "ready", url: "blob:space-1" });
  });

  it("retries a failed read of an icon the device holds, and a view that appears later asks again", async () => {
    const { loader, deps } = rig();
    deps.avatarImage.mockRejectedValue({ code: "scoped_internal" });
    const release = loader.retain(SPACE_ID, OP_1, { spaceId: SPACE_ID, available: true });
    await settle();
    for (const delay of DEFAULT_IMAGE_LOADER_OPTIONS.retryDelaysMs) await vi.advanceTimersByTimeAsync(delay);
    const attempts = deps.avatarImage.mock.calls.length;
    expect(attempts).toBe(DEFAULT_IMAGE_LOADER_OPTIONS.retryDelaysMs.length + 1);
    expect(loader.snapshot(SPACE_ID).status).toBe("failed");

    // It stopped asking; the next view to show the icon asks again, and now it arrives.
    deps.avatarImage.mockResolvedValue(image());
    loader.retain(SPACE_ID, OP_1, { spaceId: SPACE_ID, available: true });
    await settle();
    expect(loader.snapshot(SPACE_ID).status).toBe("ready");
    release();
  });

  it("shows nothing for a Space whose icon was cleared", async () => {
    const { loader, deps } = rig();
    deps.avatarImage.mockResolvedValueOnce({ image: null });
    loader.retain(SPACE_ID, OP_1, { spaceId: SPACE_ID, available: true });
    await settle();
    expect(loader.snapshot(SPACE_ID)).toEqual({ status: "none", url: null });
  });

  it("loads a new icon (a new operation id) behind the old one, and revokes the old URL later", async () => {
    const { loader, deps } = rig();
    loader.retain(SPACE_ID, OP_1, { spaceId: SPACE_ID, available: true });
    await settle();
    loader.retain(SPACE_ID, OP_2, { spaceId: SPACE_ID, available: true });
    expect(loader.snapshot(SPACE_ID)).toEqual({ status: "loading", url: "blob:space-1" });
    await settle();
    expect(loader.snapshot(SPACE_ID)).toEqual({ status: "ready", url: "blob:space-2" });
    await vi.advanceTimersByTimeAsync(DEFAULT_IMAGE_LOADER_OPTIONS.revokeGraceMs);
    expect(deps.revokeObjectUrl).toHaveBeenCalledWith("blob:space-1");
  });

  it("loads the same icon once for every view, and each Space on its own", async () => {
    const { loader, deps } = rig();
    loader.retain(SPACE_ID, OP_1, { spaceId: SPACE_ID, available: true });
    loader.retain(SPACE_ID, OP_1, { spaceId: SPACE_ID, available: true });
    loader.retain(OTHER_SPACE, OP_1, { spaceId: OTHER_SPACE, available: true });
    await settle();
    expect(deps.avatarImage).toHaveBeenCalledTimes(2);
    expect(loader.snapshot(SPACE_ID).url).not.toBe(loader.snapshot(OTHER_SPACE).url);
  });

  it("does not reload when a fetch flips the summary to held: the version is the operation, not the custody", async () => {
    const { loader, deps } = rig();
    loader.retain(SPACE_ID, OP_1, { spaceId: SPACE_ID, available: false });
    await settle();
    loader.retain(SPACE_ID, OP_1, { spaceId: SPACE_ID, available: true });
    await settle();
    expect(deps.fetchAvatar).toHaveBeenCalledTimes(1);
    expect(deps.avatarImage).toHaveBeenCalledTimes(1);
  });
});
