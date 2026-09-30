import { describe, expect, it, vi } from "vitest";

import type { DeletedScopedSpace } from "./scopedDeletedSpaces";
import { createDeletedSpaceHandler, type DeletedSpaceEffects } from "./useScopedDeletedSpaces";

const FILM_CLUB: DeletedScopedSpace = { accountId: "1".repeat(64), spaceId: "b".repeat(64), name: "Film Club" };
const BOOK_CLUB: DeletedScopedSpace = { accountId: "1".repeat(64), spaceId: "c".repeat(64), name: "Book Club" };

function effects(overrides: Partial<DeletedSpaceEffects> = {}): DeletedSpaceEffects {
  return {
    notify: vi.fn(),
    connectedVoiceSpaceId: vi.fn(() => null),
    leaveVoice: vi.fn(async () => {}),
    leaveSpace: vi.fn(async () => ({ ok: true }) as const),
    ...overrides,
  };
}

describe("createDeletedSpaceHandler", () => {
  it("tells the member and leaves the Space", async () => {
    const fake = effects();
    await createDeletedSpaceHandler(fake)(FILM_CLUB);
    expect(fake.notify).toHaveBeenCalledWith(FILM_CLUB);
    expect(fake.leaveSpace).toHaveBeenCalledWith(FILM_CLUB.spaceId);
    expect(fake.leaveVoice).not.toHaveBeenCalled();
  });

  it("tells the member once, however often the list shows the Space, but tries the leave again", async () => {
    const fake = effects({
      leaveSpace: vi.fn(async () => ({ ok: false, errorCode: "device_unlock_failed" }) as const),
    });
    const handle = createDeletedSpaceHandler(fake);
    await handle(FILM_CLUB);
    await handle(FILM_CLUB);
    expect(fake.notify).toHaveBeenCalledTimes(1);
    expect(fake.leaveSpace).toHaveBeenCalledTimes(2);
  });

  it("does not start a second leave of a Space while one is under way", async () => {
    let finish: () => void = () => {};
    const fake = effects({
      leaveSpace: vi.fn(
        () =>
          new Promise<{ ok: true }>((resolve) => {
            finish = () => resolve({ ok: true });
          }),
      ),
    });
    const handle = createDeletedSpaceHandler(fake);
    const first = handle(FILM_CLUB);
    await handle(FILM_CLUB);
    expect(fake.leaveSpace).toHaveBeenCalledTimes(1);
    finish();
    await first;
    // Once it settled, the next sighting of the Space leaves it again.
    const again = handle(FILM_CLUB);
    finish();
    await again;
    expect(fake.leaveSpace).toHaveBeenCalledTimes(2);
  });

  it("leaves the voice channel first when this device is in a call in that Space", async () => {
    const order: string[] = [];
    const fake = effects({
      connectedVoiceSpaceId: vi.fn(() => FILM_CLUB.spaceId),
      leaveVoice: vi.fn(async () => {
        order.push("voice");
      }),
      leaveSpace: vi.fn(async () => {
        order.push("space");
        return { ok: true } as const;
      }),
    });
    await createDeletedSpaceHandler(fake)(FILM_CLUB);
    expect(order).toEqual(["voice", "space"]);
  });

  it("leaves a call in another Space alone", async () => {
    const fake = effects({ connectedVoiceSpaceId: vi.fn(() => BOOK_CLUB.spaceId) });
    await createDeletedSpaceHandler(fake)(FILM_CLUB);
    expect(fake.leaveVoice).not.toHaveBeenCalled();
  });

  it("handles several Spaces deleted at once, each told and left on its own", async () => {
    const fake = effects();
    const handle = createDeletedSpaceHandler(fake);
    await Promise.all([handle(FILM_CLUB), handle(BOOK_CLUB)]);
    expect(fake.notify).toHaveBeenCalledTimes(2);
    expect(vi.mocked(fake.leaveSpace).mock.calls.map(([id]) => id)).toEqual([
      FILM_CLUB.spaceId,
      BOOK_CLUB.spaceId,
    ]);
  });
});
