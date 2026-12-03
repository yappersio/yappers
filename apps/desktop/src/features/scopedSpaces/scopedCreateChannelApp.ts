// Creating an app room in one step (2026-11-29): the channel is made first, then its Yapp is
// pinned. A failed pin never undoes the room: it stays empty with its own "Set app" action, and
// the dialog says what happened. Pure apart from the two actions it calls, so the order and the
// failure outcome are testable without rendering.

import { commandErrorCode } from "../../bridge/commandErrors";
import { webxdcSetChannelApp } from "../../bridge/webxdcBridge";
import type { MessageCatalog } from "../../i18n/types";

import {
  attemptCreateChannel,
  type CreateChannelAttempt,
  type CreateChannelProgress,
  type CreateChannelState,
} from "./scopedCreateChannelFlow";

/** The `.xdc` a person picked in the create dialog, ready for the room's pin. */
export interface ChannelAppBundle {
  fileName: string;
  bytes: Uint8Array;
}

type SetChannelApp = typeof webxdcSetChannelApp;

/**
 * Makes the channel, then pins `app` into it when it is an app room and this visit has not done
 * so already. A pin failure is reported on the created attempt (`appErrorCode`) while the room
 * stays; a retry repeats only the pin and the optional steps still owed.
 */
export async function createChannelAndSetApp(
  state: CreateChannelState,
  spaceId: string,
  messages: MessageCatalog,
  syncWithCategory: boolean,
  progress: CreateChannelProgress,
  app: ChannelAppBundle | null,
  setApp: SetChannelApp = webxdcSetChannelApp,
): Promise<CreateChannelAttempt> {
  const attempt = await attemptCreateChannel(
    state,
    spaceId,
    messages,
    syncWithCategory,
    progress,
  );
  if (attempt.kind !== "created" || app === null || progress.app) return attempt;
  try {
    await setApp(spaceId, attempt.channelId, app.fileName, app.bytes, { resetState: false });
    progress.app = true;
    return attempt;
  } catch (failure) {
    return { ...attempt, appErrorCode: commandErrorCode(failure) };
  }
}

export interface CreatedChannelOutcome {
  channelId: string;
  /** The room opens; nothing else is owed. */
  close: boolean;
  /** The dialog's feedback line while it stays open; `null` when it closes. */
  feedback: string | null;
  /** The room exists but its Yapp does not: say so in a toast while the room opens. */
  appFailed: boolean;
}

/**
 * What happens after a created attempt: a saved setting or category step keeps the dialog open
 * for Try again; with none owed the dialog closes. A failed Yapp alone never holds it open.
 */
export function createdChannelOutcome(
  attempt: Extract<CreateChannelAttempt, { kind: "created" }>,
  messages: MessageCatalog,
): CreatedChannelOutcome {
  const failures = [attempt.settingsError, attempt.categoryError]
    .filter((message): message is string => message !== null && message !== undefined)
    .join(" ");
  const appFailed = attempt.appErrorCode !== null && attempt.appErrorCode !== undefined;
  if (failures.length === 0) {
    return { channelId: attempt.channelId, close: true, feedback: null, appFailed };
  }
  const appNote = appFailed ? messages.createForms.roomAppSetFailedLine : null;
  return {
    channelId: attempt.channelId,
    close: false,
    feedback: [appNote, failures].filter((message): message is string => message !== null).join(" "),
    appFailed: false,
  };
}
