import { describe, expect, it, vi } from "vitest";

import { enCatalog } from "../../i18n/catalogs/en";

import {
  changeShareBestFor,
  changeShareQuality,
  changeShareSound,
  changeShareSource,
  stopShare,
  type ShareActionDependencies,
} from "./shareActions";
import type { ShareController, ShareResult } from "./shareController";

function setup(answers: { share?: ShareResult } = {}) {
  const notices: { tone: string; title: string; action?: { label: string; onAction(): void } }[] =
    [];
  const openCaptureSettings = vi.fn();
  const share = {
    changeSource: vi.fn(async () => answers.share ?? { ok: true }),
    setQuality: vi.fn(async () => answers.share ?? { ok: true }),
    setBestFor: vi.fn(async () => answers.share ?? { ok: true }),
    setSound: vi.fn(async () => answers.share ?? { ok: true }),
    stop: vi.fn(async () => undefined),
  } as unknown as ShareController;
  const dependencies: ShareActionDependencies = {
    share,
    text: () => enCatalog.screenShare,
    notify: (notice) => notices.push(notice),
    openCaptureSettings,
  };
  return { dependencies, notices, share, openCaptureSettings };
}

describe("changing the source of a share", () => {
  it("says nothing when it worked, was cancelled, or was already going", async () => {
    for (const answer of [
      { ok: true },
      { ok: false, reason: "cancelled" },
      { ok: false, reason: "busy" },
    ] as ShareResult[]) {
      const { dependencies, notices, share } = setup({ share: answer });
      expect(await changeShareSource(dependencies)).toEqual(answer);
      expect(share.changeSource).toHaveBeenCalledOnce();
      expect(notices).toEqual([]);
    }
  });

  it("tells where macOS allows the capture it refused, with a way there", async () => {
    const { dependencies, notices, openCaptureSettings } = setup({
      share: { ok: false, reason: "capture_denied" },
    });
    await changeShareSource(dependencies);
    expect(notices).toHaveLength(1);
    expect(notices[0]?.title).toBe(enCatalog.screenShare.captureDenied);
    expect(notices[0]?.action?.label).toBe(enCatalog.screenShare.openSettings);
    notices[0]?.action?.onAction();
    expect(openCaptureSettings).toHaveBeenCalledOnce();
  });

  it("tells a capture that failed, and the old source goes on", async () => {
    const { dependencies, notices } = setup({
      share: { ok: false, reason: "capture_failed", name: "NotReadableError" },
    });
    await changeShareSource(dependencies);
    expect(notices).toEqual([
      { tone: "warning", title: enCatalog.screenShare.changeSourceFailed },
    ]);
  });

  it("tells the backend's refusal in its own words", async () => {
    const { dependencies, notices } = setup({
      share: { ok: false, reason: "backend", code: "screen_share_not_live" },
    });
    await changeShareSource(dependencies);
    expect(notices).toEqual([
      { tone: "warning", title: enCatalog.screenShare.startFailure("backend", "screen_share_not_live") },
    ]);
  });
});

describe("changing Best for on a live share", () => {
  it("hands the choice to the controller without a restart", async () => {
    const { dependencies, notices, share } = setup();
    expect(await changeShareBestFor("text", dependencies)).toEqual({ ok: true });
    expect(share.setBestFor).toHaveBeenCalledWith("text");
    expect(notices).toEqual([]);
  });

  it("tells a refusal in the quality words", async () => {
    const { dependencies, notices } = setup({
      share: { ok: false, reason: "unsupported" },
    });
    await changeShareBestFor("motion", dependencies);
    expect(notices).toEqual([
      { tone: "warning", title: enCatalog.screenShare.qualityFailed },
    ]);
  });
});

describe("turning the sound of a share on or off", () => {
  it("hands the choice to the controller and says nothing of a success or a second click", async () => {
    for (const answer of [{ ok: true }, { ok: false, reason: "busy" }] as ShareResult[]) {
      const { dependencies, notices, share } = setup({ share: answer });
      expect(await changeShareSound(false, dependencies)).toEqual(answer);
      expect(share.setSound).toHaveBeenCalledWith(false);
      expect(notices).toEqual([]);
    }
  });

  it("tells that the sound could not change, and the stream goes on as it was", async () => {
    for (const answer of [
      { ok: false, reason: "unsupported" },
      { ok: false, reason: "backend", code: "screen_share_sound_unavailable" },
    ] as ShareResult[]) {
      const { dependencies, notices } = setup({ share: answer });
      await changeShareSound(true, dependencies);
      expect(notices).toEqual([{ tone: "warning", title: enCatalog.screenShare.soundFailed }]);
    }
  });
});

describe("changing the quality of a share", () => {
  const quality = { resolution: "p720", frameRate: 15, bestFor: "motion" } as const;

  it("hands the quality to the controller and says nothing of a success", async () => {
    const { dependencies, notices, share } = setup();
    expect(await changeShareQuality(quality, dependencies)).toEqual({ ok: true });
    expect(share.setQuality).toHaveBeenCalledWith(quality);
    expect(notices).toEqual([]);
  });

  it("tells that the quality is not available while live, for a codec or a refusal", async () => {
    for (const answer of [
      { ok: false, reason: "unsupported" },
      { ok: false, reason: "backend", code: "screen_share_invalid_settings" },
    ] as ShareResult[]) {
      const { dependencies, notices } = setup({ share: answer });
      await changeShareQuality(quality, dependencies);
      expect(notices).toEqual([{ tone: "warning", title: enCatalog.screenShare.qualityFailed }]);
    }
  });

  it("says nothing when another change is under way or the share ended meanwhile", async () => {
    for (const answer of [
      { ok: false, reason: "busy" },
      { ok: false, reason: "cancelled" },
    ] as ShareResult[]) {
      const { dependencies, notices } = setup({ share: answer });
      await changeShareQuality(quality, dependencies);
      expect(notices).toEqual([]);
    }
  });
});

describe("stopping", () => {
  it("stops the share without a word", async () => {
    const { dependencies, notices, share } = setup();
    await stopShare(dependencies);
    expect(share.stop).toHaveBeenCalledOnce();
    expect(notices).toEqual([]);
  });
});
