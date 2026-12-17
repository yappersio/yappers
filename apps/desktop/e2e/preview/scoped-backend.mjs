import { connectionPrivacyHandlers } from "./connection-privacy.mjs";
import { friendSafetyHandlers } from "./friend-safety-backend.mjs";
import { reportingHandlers } from "./reporting-backend.mjs";
import { groupHandlers } from "./groups-backend.mjs";
import { accountsHandlers } from "./accounts-backend.mjs";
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
// Wave-3 commands (scoped-presence.mjs, and scoped-spaces.mjs's/scoped-
// messages.mjs's own settings, presence and reaction commands) are the one
// exception: no bridge parses them yet, so their shape follows the planned
// contract (backend-dto-contract.md) directly, and a wave-3 field that would
// break today's frozen parser for an existing command answers through its
// own small command instead (each site's own comment explains why).

import { communityCatalogHandlers } from "./community-catalog-backend.mjs";
import { dmCallBackend } from "./dm-call-backend.mjs";
import { mailboxHandlers } from "./mailbox-backend.mjs";
import { relayHandlers } from "./relay-backend.mjs";
import { saveFileHandlers } from "./save-file-backend.mjs";
import { createScopedContext, scope } from "./scoped-context.mjs";
import { governanceHandlers } from "./scoped-governance.mjs";
import { linkPreviewHandlers } from "./scoped-link-preview.mjs";
import { messageHandlers } from "./scoped-messages.mjs";
import { onboardingHandlers } from "./scoped-onboarding.mjs";
import { expressionsHandlers } from "./scoped-expressions.mjs";
import { presenceHandlers, typingScript } from "./scoped-presence.mjs";
import { screenShareBackend } from "./screen-share-backend.mjs";
import { sharedContentHandlers } from "./scoped-shared-content.mjs";
import { spaceHandlers } from "./scoped-spaces.mjs";
import { wordFilterHandlers } from "./scoped-word-filter.mjs";
import { voiceBackend } from "./scoped-voice.mjs";
import { shortCodeHandlers } from "./short-code-backend.mjs";
import { soundboardHandlers } from "./scoped-soundboard.mjs";
import { pushSettingsHandlers } from "./push-settings.mjs";
import { messageRecord } from "./scoped-state.mjs";

/**
 * `world` is `buildPreviewWorld(scenario)`; `host` is described on
 * `createScopedContext`. `invoke` answers a clone, never live state; `tick`
 * moves the voice and DM call speaking sets and the Night mockup's scripted
 * typist on.
 */
export function createScopedBackend(world, host) {
  const context = createScopedContext(world, host);
  const privacy = connectionPrivacyHandlers(context);
  const voice = voiceBackend(context);
  const typing = typingScript(context);
  const dmCalls = dmCallBackend(context);
  const screenShare = screenShareBackend(context);
  const spaces = spaceHandlers(context);
  const groups = groupHandlers(context, spaces, voice.commands);
  const commands = {
    ...accountsHandlers(world),
    ...friendSafetyHandlers(),
    ...reportingHandlers(context),
    ...spaces,
    ...groups.commands,
    ...dmCalls.commands,
    // The word filter (test round 1, T34) wraps the message commands it changes the meaning of.
    ...wordFilterHandlers(context, messageHandlers(context)),
    ...sharedContentHandlers(context),
    ...expressionsHandlers(context),
    ...linkPreviewHandlers(context),
    ...governanceHandlers(context),
    ...onboardingHandlers(context),
    ...voice.commands,
    ...soundboardHandlers(context),
    ...screenShare.commands,
    ...presenceHandlers(context),
    ...mailboxHandlers(context),
    ...relayHandlers(context),
    ...communityCatalogHandlers(context, privacy.isPrivate),
    ...saveFileHandlers(context),
    ...shortCodeHandlers(context),
    ...privacy.commands,
    ...pushSettingsHandlers(context, privacy.isPrivate),
  };

  return {
    receiveTimelineMessage(spaceId, channelId, text) {
      const channel = context.space(spaceId).channels.find((candidate) => candidate.channelId === channelId);
      const incoming = messageRecord("tokyo", "general", world.localKey, channel.messages.length, ["aiko", 0, text]);
      channel.messages.push({ ...incoming, createdAtMs: Date.now() });
      context.invalidate(scope.channel(spaceId, channelId));
    },
    handles(command) {
      return Object.hasOwn(commands, command);
    },
    async invoke(command, args) {
      if (!Object.hasOwn(commands, command)) {
        throw { code: `unexpected_mock_command:${command}` };
      }
      const failure = world.failures[command];
      if (failure !== undefined) throw { code: failure };
      return structuredClone(await commands[command](args ?? {}));
    },
    tick() {
      voice.tick();
      dmCalls.tick();
      typing.tick();
      screenShare.tick();
    },
    /** From the console: `__HUB_PREVIEW__.backend.dmCall.ring("kenji")` rings this device. */
    dmCall: dmCalls.controls,
    groups: groups.controls,
    /** From the console: `__HUB_PREVIEW__.backend.screenShare.endStream("aiko")` ends a stream. */
    screenShare: screenShare.controls,
  };
}
