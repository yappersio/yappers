// The scoped preview backend: every scoped, voice, channel access, roles,
// moderation, join and invite, categories, search, attachments, mailbox and
// relay command the frontend's bridges call (`src/bridge/scoped*Bridge.ts`,
// `mailboxSettingsBridge.ts`, `relaySettingsBridge.ts`,
// `globalShortcutBridge.ts` and the attachment selection wrappers in
// `backend.ts`), over in-memory state that mutations
// really change, with the events the frontend listens to. It is what
// `installTauriMock` (../product-shell-mock.mjs) falls through to for a
// command it does not know itself.
//
// Responses are shaped exactly as the Tauri commands shape them, so every one
// passes the bridges' strict parsers; refusals are `{ code }` with the same
// closed codes. The scenario's `failures` fail named reads before they run.

import { mailboxHandlers } from "./mailbox-backend.mjs";
import { relayHandlers } from "./relay-backend.mjs";
import { createScopedContext } from "./scoped-context.mjs";
import { governanceHandlers } from "./scoped-governance.mjs";
import { messageHandlers } from "./scoped-messages.mjs";
import { spaceHandlers } from "./scoped-spaces.mjs";
import { voiceBackend } from "./scoped-voice.mjs";

/**
 * `world` is `buildPreviewWorld(scenario)`; `host` is described on
 * `createScopedContext`. `invoke` answers a clone, never live state; `tick`
 * moves the voice speaking set on.
 */
export function createScopedBackend(world, host) {
  const context = createScopedContext(world, host);
  const voice = voiceBackend(context);
  const commands = {
    ...spaceHandlers(context),
    ...messageHandlers(context),
    ...governanceHandlers(context),
    ...voice.commands,
    ...mailboxHandlers(context),
    ...relayHandlers(context),
  };

  return {
    handles(command) {
      return Object.hasOwn(commands, command);
    },
    async invoke(command, args) {
      if (!Object.hasOwn(commands, command)) {
        throw { code: `unexpected_mock_command:${command}` };
      }
      const failure = world.failures[command];
      if (failure !== undefined) throw { code: failure };
      return structuredClone(commands[command](args ?? {}));
    },
    tick() {
      voice.tick();
    },
  };
}
