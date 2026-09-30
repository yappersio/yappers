import { describe, expect, it, vi } from "vitest";

import type { PhotoApplyResult } from "../../shared/ui/photo/PhotoCropDialog";
import type { EncodedPhoto } from "../../shared/ui/photo/photoEncoding";

import { applySpaceIcon, spaceIconRefusal, type SpaceIconApplyDeps } from "./spaceIconApply";

const PHOTO: EncodedPhoto = { bytes: Uint8Array.of(1, 2, 3), mediaType: "image/png", side: 256 };
const THEIRS = "b".repeat(64);
const MINE = "a".repeat(64);
const CHANGED_AGAIN = "It changed again.";

/** A rig whose current icon is `current()` and whose reader answers `answer` when asked. */
function rig(options: {
  openedOver: string | null;
  current: () => string | null;
  answer?: "accept" | "decline";
  save?: PhotoApplyResult;
}) {
  const save = vi.fn<SpaceIconApplyDeps["save"]>(async () => options.save ?? { ok: true });
  let asked = 0;
  const questionFailures: string[] = [];
  const deps: SpaceIconApplyDeps = {
    openedOver: options.openedOver,
    current: options.current,
    save,
    async askReplace(action) {
      asked += 1;
      if (options.answer !== "accept") return false;
      const outcome = await action();
      if (outcome.ok) return true;
      // A failure stays in the question; this reader then declines.
      questionFailures.push(outcome.message);
      return false;
    },
    changedAgain: CHANGED_AGAIN,
  };
  return { deps, save, questionFailures, asked: () => asked };
}

describe("what a refused icon change says", () => {
  const lines = { notAllowed: "Not allowed.", gone: "Gone.", other: (code: string) => `Other: ${code}` };

  it("tells a lost permission from a lost Space, and passes anything else on", () => {
    expect(spaceIconRefusal("scoped_rejected", lines)).toBe("Not allowed.");
    expect(spaceIconRefusal("scoped_not_found", lines)).toBe("Gone.");
    expect(spaceIconRefusal("scoped_not_member", lines)).toBe("Gone.");
    expect(spaceIconRefusal("scoped_network_unavailable", lines)).toBe("Other: scoped_network_unavailable");
  });
});

describe("applying a Space icon over one that may have changed", () => {
  it("saves at once when the icon is the one the dialog opened over, and never asks", async () => {
    const { deps, save, asked } = rig({ openedOver: MINE, current: () => MINE });
    expect(await applySpaceIcon(deps, PHOTO)).toEqual({ ok: true });
    expect(save).toHaveBeenCalledWith(PHOTO);
    expect(asked()).toBe(0);
  });

  it("saves over no icon at all the same way", async () => {
    const { deps, save } = rig({ openedOver: null, current: () => null });
    expect(await applySpaceIcon(deps, PHOTO)).toEqual({ ok: true });
    expect(save).toHaveBeenCalledTimes(1);
  });

  it("reports a failed save as it is, without asking", async () => {
    const failure: PhotoApplyResult = { ok: false, message: "No permission." };
    const { deps, asked } = rig({ openedOver: MINE, current: () => MINE, save: failure });
    expect(await applySpaceIcon(deps, PHOTO)).toEqual(failure);
    expect(asked()).toBe(0);
  });

  it("asks before replacing an icon set meanwhile, and saves once the reader accepts", async () => {
    const { deps, save, asked } = rig({ openedOver: MINE, current: () => THEIRS, answer: "accept" });
    expect(await applySpaceIcon(deps, PHOTO)).toEqual({ ok: true });
    expect(asked()).toBe(1);
    expect(save).toHaveBeenCalledTimes(1);
  });

  it("keeps the dialog open, silently and unsaved, when the reader declines", async () => {
    const { deps, save } = rig({ openedOver: MINE, current: () => THEIRS, answer: "decline" });
    expect(await applySpaceIcon(deps, PHOTO)).toEqual({ ok: false, message: null });
    expect(save).not.toHaveBeenCalled();
  });

  it("reads the icon again when the question is accepted: one that changed once more is not overwritten", async () => {
    let current: string | null = THEIRS;
    const { deps, save, questionFailures } = rig({ openedOver: MINE, current: () => current, answer: "accept" });
    const original = deps.askReplace;
    // The icon changes again while the question is open.
    deps.askReplace = async (action) => {
      current = "c".repeat(64);
      return original(action);
    };
    expect(await applySpaceIcon(deps, PHOTO)).toEqual({ ok: false, message: null });
    expect(save).not.toHaveBeenCalled();
    expect(questionFailures).toEqual([CHANGED_AGAIN]);
  });

  it("shows a save failure inside the question, with the changed-again line as a last resort", async () => {
    const withMessage = rig({
      openedOver: MINE,
      current: () => THEIRS,
      answer: "accept",
      save: { ok: false, message: "You cannot change this icon." },
    });
    expect(await applySpaceIcon(withMessage.deps, PHOTO)).toEqual({ ok: false, message: null });
    expect(withMessage.questionFailures).toEqual(["You cannot change this icon."]);

    const silent = rig({ openedOver: MINE, current: () => THEIRS, answer: "accept", save: { ok: false, message: null } });
    await applySpaceIcon(silent.deps, PHOTO);
    expect(silent.questionFailures).toEqual([CHANGED_AGAIN]);
  });
});
