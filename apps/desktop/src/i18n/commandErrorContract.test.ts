import { expect, it } from "vitest";
import { classifiedCommandCodes, presentCommandError, unclassifiedCommandCodes } from "./commandErrors";
import { supportedLocales } from "./locale";

// Source text is an input fixture, not a native build or a component test. Check the actual
// IPC serializers so adding a Rust code without copy or an explicit coarse bucket fails here.
const sources = import.meta.glob<string>([
  "../../src-tauri/src/*commands*.rs", "../../src-tauri/src/command_error.rs", "../../src-tauri/src/state.rs",
  "../../src-tauri/src/state/app_lock.rs", "../../src-tauri/src/state/deadhand.rs",
  "../../src-tauri/src/state/dm_calls.rs", "../../src-tauri/src/state/dm_attachments.rs",
  "../../src-tauri/src/state/scoped_spaces.rs", "../../src-tauri/src/state/screen_share.rs",
  "../../src-tauri/src/state/server_link.rs", "../../src-tauri/src/link_image.rs",
  "../../src-tauri/src/state/account_state_export.rs", "../../src-tauri/src/state/account_state_import.rs",
  "../../src-tauri/src/state/account_backup_buddies.rs", "../../src-tauri/src/startup_recovery.rs",
  "../../src-tauri/src/windows_update.rs", "../../src-tauri/src/voice_audio.rs",
  "../../src-tauri/src/windows_startup.rs",
], { query: "?raw", import: "default", eager: true });

function block(source: string, marker: string): string {
  const start = source.indexOf(marker);
  if (start < 0) return "";
  const open = source.indexOf("{", start);
  let depth = 0;
  for (let index = open; index < source.length; index++) {
    if (source[index] === "{") depth++;
    if (source[index] === "}" && --depth === 0) return source.slice(open, index + 1);
  }
  throw new Error(`Unclosed fixture: ${marker}`);
}

function literals(source: string): string[] {
  return [...source.matchAll(/"([a-z][a-z0-9]*(?:_[a-z0-9]+)*)"/g)].map(match => match[1]!).filter(value => value !== "macos" && value !== "windows");
}

it("covers every current command error serializer in every locale, without changing its code", () => {
  const recognized = new Set([...classifiedCommandCodes, ...unclassifiedCommandCodes]);
  const codes = new Set<string>(["store_unavailable", "audio_failed"]);
  const serializers = ["DesktopStartupFailure", "AppLockErrorKind", "DeadhandErrorKind", "DmCallErrorKind",
    "DmAttachmentErrorKind", "ScopedErrorKind", "ScreenShareErrorKind", "ServerLinkError", "SaveFileError",
    "LinkImageError", "VoiceAudioError"];
  for (const [file, text] of Object.entries(sources)) {
    const source = text.split("#[cfg(test)]")[0]!;
    const chunks = serializers.map(name => block(source, `impl ${name} {`));
    if (file.endsWith("/commands.rs") || file.endsWith("/command_error.rs")) {
      chunks.push(block(source, "impl From<DesktopStateError>"), block(source, "const fn relay_urls_code"), block(source, "const fn profile_avatar_code"));
    }
    for (const chunk of chunks) for (const code of literals(chunk)) codes.add(code);
    for (const match of source.matchAll(/\bcode:\s*"([a-z][a-z0-9_]+)"/g)) codes.add(match[1]!);
    for (const match of source.matchAll(/(?:\bErr|\bok_or)\(\s*"([a-z][a-z0-9_]+)"/g)) codes.add(match[1]!);
    if (/account_state_|account_backup_buddies|update_commands|windows_update|startup_recovery/.test(file)) {
      for (const code of literals(source).filter(code => /^(account_export_|account_import_|backup_buddy_|backup_status_|update_|desktop_updates_|startup_fresh_start_)/.test(code))) codes.add(code);
    }
  }
  expect(codes.size).toBeGreaterThan(240);
  for (const code of codes) {
    expect(recognized.has(code), `Unreviewed backend code: ${code}`).toBe(true);
    for (const locale of supportedLocales) {
      const error = presentCommandError(locale, code);
      expect(error.message.length, `${code} ${locale}`).toBeGreaterThan(15);
      expect(error.detailCode, `${code} ${locale}`).toBe(unclassifiedCommandCodes.has(code) ? code : null);
    }
  }
});

it("explains the retryable unsynced friend request in every locale", () => {
  expect(presentCommandError("en", "friend_request_not_synced").message).toBe("This request hasn't reached this device yet. Try again in a moment.");
  expect(presentCommandError("tr", "friend_request_not_synced").message).toBe("Bu istek henüz bu cihaza ulaşmadı. Birazdan tekrar dene.");
  expect(presentCommandError("de", "friend_request_not_synced").message).toBe("Diese Anfrage hat dieses Gerät noch nicht erreicht. Versuche es gleich noch einmal.");
  expect(presentCommandError("es", "friend_request_not_synced").message).toBe("Esta solicitud aún no ha llegado a este dispositivo. Reinténtalo en un momento.");
  expect(presentCommandError("fr", "friend_request_not_synced").message).toBe("Cette demande n'est pas encore arrivée sur cet appareil. Réessaie dans un instant.");
  expect(presentCommandError("pt-BR", "friend_request_not_synced").message).toBe("Este pedido ainda não chegou a este dispositivo. Tente de novo em instantes.");
  // Rule 2.1: a request to a friend is refused with its own answer.
  expect(presentCommandError("en", "friend_already_friends").message).toBe("You are friends with this account already.");
  expect(presentCommandError("tr", "friend_already_friends").message).toBe("Bu hesapla zaten arkadaşsınız.");
  expect(presentCommandError("de", "friend_already_friends").message).toBe("Ihr seid bereits befreundet.");
  expect(presentCommandError("es", "friend_already_friends").message).toBe("Ya sois amigos con esta cuenta.");
  expect(presentCommandError("fr", "friend_already_friends").message).toBe("Vous êtes déjà amis avec ce compte.");
  expect(presentCommandError("pt-BR", "friend_already_friends").message).toBe("Você já é amigo desta conta.");
});

it("explains a mini app that needs a newer host or has a mismatched file", () => {
  expect(presentCommandError("en", "webxdc_needs_newer_app").message).toContain("newer Yappers");
  expect(presentCommandError("tr", "webxdc_needs_newer_app").message).toContain("daha yeni bir Yappers");
  expect(presentCommandError("en", "webxdc_waiting_for_state").message).toContain("saved state");
  expect(presentCommandError("pt-BR", "webxdc_waiting_for_state").message).toContain("estado salvo");
  expect(presentCommandError("en", "webxdc_bundle_mismatch").message).toContain("does not match");
  expect(presentCommandError("tr", "webxdc_bundle_mismatch").message).toContain("eşleşmiyor");
  expect(presentCommandError("en", "webxdc_bundle_changed").message).toContain("changed");
  expect(presentCommandError("tr", "webxdc_bundle_changed").message).toContain("değişti");
});

it("covers every Yapp catalog refusal in every locale", () => {
  const codes = [
    "webxdc_catalog_not_configured", "webxdc_catalog_privacy_required", "webxdc_catalog_not_fetched",
    "webxdc_catalog_unknown_app", "webxdc_catalog_needs_newer_app", "webxdc_catalog_offline",
    "webxdc_catalog_too_large", "webxdc_catalog_size_mismatch", "webxdc_catalog_sha_mismatch",
    "webxdc_catalog_signature", "webxdc_catalog_invalid", "webxdc_catalog_stale",
  ];
  for (const code of codes) {
    for (const locale of supportedLocales) {
      const error = presentCommandError(locale, code);
      expect(error.message.length, `${code} ${locale}`).toBeGreaterThan(15);
      expect(error.detailCode, `${code} ${locale}`).toBeNull();
    }
  }
});

it("names the whole app, not one Yapp, when the saved data format cannot be opened", () => {
  for (const locale of supportedLocales) {
    expect(presentCommandError(locale, "store_schema_reset_required").message, locale).not.toMatch(/Yapp/u);
  }
});
