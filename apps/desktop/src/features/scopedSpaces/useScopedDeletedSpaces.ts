// What a member's device does when a Space's owner deleted it (test round 1,
// T29a). The Space list no longer shows the Space (`scopedDeletedSpaces.ts`),
// so this tells the member once -- "<Space> was deleted by its owner." -- and
// leaves the Space for them, which is how the backend takes a deleted Space
// off a member's device: the leave authors nothing in its channels, and the
// account's other devices hide it too. It runs the same for a device that was
// offline when the Space was deleted, the first time its sync brings the
// deletion in. A voice call in that Space ends first. A leave that fails (the
// device is locked, say) is tried again the next time the Space list shows the
// Space, without a second notice.
//
// What the backend keeps on disk after the leave (messages, attachments and
// keys stay, hidden, until a purge exists) is not touched here.
//
// `createDeletedSpaceHandler` takes its effects, so the rule is testable
// without the toast deck, the voice store or the bridge.

import { useEffect, useRef } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { toast } from "../../shared/ui/overlay/toast";

import {
  subscribeDeletedScopedSpaces,
  takeDeletedScopedSpaces,
  type DeletedScopedSpace,
} from "./scopedDeletedSpaces";
import { leaveScopedSpaceAction } from "./scopedModerationActions";
import type { ScopedActionResult } from "./scopedSpaceActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { leaveScopedVoiceChannel } from "./scopedVoiceActions";
import { scopedVoiceStore } from "./scopedVoiceStore";

/** How many Spaces one session remembers having told the member about (oldest out). */
const REMEMBERED_NOTICES = 256;

export interface DeletedSpaceEffects {
  /** Tells the member, once per Space. */
  notify(space: DeletedScopedSpace): void;
  /** The Space of the voice channel this device is in, if any. */
  connectedVoiceSpaceId(): string | null;
  leaveVoice(): Promise<void>;
  leaveSpace(spaceId: string): Promise<ScopedActionResult>;
}

/** The handler for one deleted Space; it keeps what it has told and what it is leaving. */
export function createDeletedSpaceHandler(
  effects: DeletedSpaceEffects,
): (space: DeletedScopedSpace) => Promise<void> {
  const told = new Set<string>();
  const leaving = new Set<string>();

  return async (space) => {
    if (!told.has(space.spaceId)) {
      told.add(space.spaceId);
      if (told.size > REMEMBERED_NOTICES) {
        const oldest = told.values().next().value;
        if (oldest !== undefined) told.delete(oldest);
      }
      effects.notify(space);
    }
    // A leave already under way settles the Space; the list is read again when it does.
    if (leaving.has(space.spaceId)) return;
    leaving.add(space.spaceId);
    try {
      if (effects.connectedVoiceSpaceId() === space.spaceId) await effects.leaveVoice();
      await effects.leaveSpace(space.spaceId);
    } finally {
      leaving.delete(space.spaceId);
    }
  };
}

/** Handles every Space a fetch queued as deleted, for as long as the shell holds `accountId`. */
export function useScopedDeletedSpaces(accountId: string): void {
  const { messages } = useI18n();
  const text = useRef(messages.spaceManage);
  text.current = messages.spaceManage;

  useEffect(() => {
    const handle = createDeletedSpaceHandler({
      notify: (space) => {
        toast.show({
          tone: "info",
          title: text.current.spaceDeletedByOwnerNotice(space.name),
          duration: "persistent",
          dedupeKey: `space-deleted:${space.spaceId}`,
          owner: "scoped-spaces",
        });
      },
      connectedVoiceSpaceId: () => scopedVoiceStore.getState().voice?.channel?.spaceId ?? null,
      leaveVoice: () => leaveScopedVoiceChannel(scopedVoiceStore, scopedSpaceQueryStore),
      leaveSpace: (spaceId) => leaveScopedSpaceAction(scopedSpaceQueryStore, spaceId),
    });
    const drain = () => {
      for (const space of takeDeletedScopedSpaces(accountId)) void handle(space);
    };
    drain();
    return subscribeDeletedScopedSpaces(drain);
  }, [accountId]);
}
