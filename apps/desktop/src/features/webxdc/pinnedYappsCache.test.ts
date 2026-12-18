import { beforeEach, describe, expect, it } from "vitest";

import type { ConversationMessageSnapshot } from "../../bridge/backend";
import type { ScopedMessage } from "../../bridge/scopedMessageDto";
import {
  channelPinnedPage,
  dmPinnedPage,
  PINNED_YAPPS_CACHE_MAX_BYTES,
  PINNED_YAPPS_CACHE_MAX_ENTRIES,
  pinnedYappsCacheSizes,
  rememberChannelPinnedPage,
  rememberDmPinnedPage,
  resetPinnedYappsCache,
} from "./pinnedYappsCache";

const page = (text: string) => [{ text }] as unknown as readonly ConversationMessageSnapshot[];

beforeEach(() => {
  resetPinnedYappsCache();
});

describe("the pinned Yapps page cache", () => {
  it("bounds DM and channel pages by entries and drops the least recently used", () => {
    for (let index = 0; index <= PINNED_YAPPS_CACHE_MAX_ENTRIES; index += 1) {
      rememberDmPinnedPage(`peer-${index}`, page(`dm-${index}`));
    }
    expect(dmPinnedPage("peer-0")).toBeUndefined();
    expect(dmPinnedPage(`peer-${PINNED_YAPPS_CACHE_MAX_ENTRIES}`)).toBeDefined();
    rememberChannelPinnedPage("space:channel", [] as readonly ScopedMessage[]);
    expect(pinnedYappsCacheSizes().channel).toBe(1);
  });

  it("does not retain a pinned page past the byte budget", () => {
    rememberDmPinnedPage("huge", page("x".repeat(PINNED_YAPPS_CACHE_MAX_BYTES + 1)));
    expect(dmPinnedPage("huge")).toBeUndefined();
    rememberDmPinnedPage("small", page("ok"));
    expect(pinnedYappsCacheSizes().dm).toBe(1);
  });
});
