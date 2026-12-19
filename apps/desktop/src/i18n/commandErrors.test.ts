import { describe, expect, it } from "vitest";
import { enCatalog } from "./catalogs/en";
import { esCatalog } from "./catalogs/es";
import { trCatalog } from "./catalogs/tr";
import { classifiedCommandCodes, commandErrorMessage, presentCommandError, serverLinkErrorCode, unclassifiedCommandCodes } from "./commandErrors";
import { communicationErrorCopy } from "./communicationErrorCopy";
import { supportedLocales } from "./locale";
import { securityErrorCopy } from "./securityErrorCopy";

describe("six-language command error presentation", () => {
  it("tells both pairing roles to check this device when a fresh code appears expired", () => {
    const expected = {
      en: /this device’s date and time/,
      tr: /bu cihazın tarih ve saatini/,
      de: /Datum und Uhrzeit auf diesem Gerät/,
      es: /fecha y la hora de este dispositivo/,
      fr: /date et l’heure de cet appareil/,
      "pt-BR": /data e a hora deste dispositivo/,
    };
    for (const code of ["pairing_code_expired", "pairing_invitation_expired"]) {
      for (const locale of supportedLocales) {
        expect(commandErrorMessage(locale, code, "onboarding.error")).toMatch(expected[locale]);
      }
      expect(esCatalog.onboarding.error(code)).toMatch(expected.es);
    }
    expect(esCatalog.onboarding.failureDetail("invitation_expired")).toMatch(expected.es);
  });

  it("names the join-link capacity and recovery action in every locale", () => {
    const expected = {
      en: /64 active links.*Revoke/,
      tr: /64 etkin bağlantı.*iptal et/,
      de: /64 aktive Links.*Widerrufe/,
      es: /64 enlaces activos.*Revoca/,
      fr: /64 liens actifs.*Révoque/,
      "pt-BR": /64 links ativos.*Revogue/,
    } as const;
    for (const locale of supportedLocales) {
      expect(commandErrorMessage(locale, "scoped_join_links_full", "scopedSpaces.errorMessage"), locale)
        .toMatch(expected[locale]);
    }
  });
  it("gives classified codes short human copy in every language without code or debug text", () => {
    expect(classifiedCommandCodes.length).toBeGreaterThan(180);
    for (const code of classifiedCommandCodes) {
      const messages = supportedLocales.map(locale => presentCommandError(locale, code));
      for (const [index, locale] of supportedLocales.entries()) {
        const { message, detailCode } = messages[index]!;
        expect(detailCode, `${code} ${locale}`).toBeNull();
        expect(message.length, `${code} ${locale}`).toBeLessThan(250);
        if (code.includes("_")) expect(message, `${code} ${locale}`).not.toContain(code);
        expect(message, `${code} ${locale}`).not.toMatch(/::|\{.*\}|[a-z]+_[a-z]+/);
      }
      expect(new Set(messages.map(({ message }) => message)).size, code).toBe(supportedLocales.length);
    }
  });

  it("has a native message for every contextual row in every language", () => {
    const rows = [...communicationErrorCopy, ...securityErrorCopy];
    expect(rows.length).toBeGreaterThan(380);
    for (const [context, code, value] of rows) {
      for (const locale of supportedLocales) {
        expect(value[locale].trim().length, `${context}:${code} ${locale}`).toBeGreaterThan(0);
      }
      for (const locale of supportedLocales.slice(1)) {
        expect(value[locale], `${context}:${code} ${locale}`).not.toBe(value.en);
      }
    }
  });

  it("gives every unknown/coarse code exactly the same generic message and a safe detail code", () => {
    const genericMessages: string[] = [];
    for (const locale of supportedLocales) {
      const generic = presentCommandError(locale, "future_code").message;
      genericMessages.push(generic);
      for (const code of [...unclassifiedCommandCodes, "future_code", "another_future_code"]) {
        expect(presentCommandError(locale, code)).toEqual({ message: generic, detailCode: code });
        expect(commandErrorMessage(locale, code)).toContain(code);
      }
      for (const value of [null, undefined, "Rejected { path: C:\\secret }", { code: "scoped_rejected" }, 5]) {
        expect(presentCommandError(locale, value)).toEqual({ message: generic, detailCode: "backend_unavailable" });
        expect(commandErrorMessage(locale, value)).not.toContain("secret");
      }
    }
    expect(new Set(genericMessages).size).toBe(supportedLocales.length);
  });

  it("keeps important recovery actions precise", () => {
    for (const locale of supportedLocales) {
      expect(commandErrorMessage(locale, "account_restore_device_limit", "recovery.restoreReason"), locale)
        .toBe(presentCommandError(locale, "account_restore_device_limit").message);
    }
    expect(presentCommandError("en", "account_restore_device_limit").message).toContain("Remove a device on another device");
    expect(presentCommandError("tr", "account_restore_device_limit").message).toContain("tekrar dene");
    expect(presentCommandError("de", "account_restore_device_limit").message).toContain("anderen Gerät ein Gerät");
    expect(presentCommandError("es", "account_restore_device_limit").message).toContain("en otro dispositivo");
    expect(presentCommandError("fr", "account_restore_device_limit").message).toContain("depuis un autre appareil");
    expect(presentCommandError("pt-BR", "account_restore_device_limit").message).toContain("em outro dispositivo");
    expect(commandErrorMessage("en", "app_locked")).toContain("Unlock");
    expect(commandErrorMessage("tr", "app_locked")).toContain("Kilidi açıp");
    expect(commandErrorMessage("de", "app_locked")).toContain("Entsperre");
    expect(commandErrorMessage("es", "app_locked")).toContain("Desbloquéalo");
    expect(commandErrorMessage("fr", "app_locked")).toContain("Déverrouille");
    expect(commandErrorMessage("pt-BR", "app_locked")).toContain("Desbloqueie");
    expect(commandErrorMessage("en", "code_expired")).toContain("new one");
    expect(commandErrorMessage("tr", "code_expired")).toContain("Yeni bir kod");
    expect(commandErrorMessage("de", "code_expired")).toContain("neuen");
    expect(commandErrorMessage("es", "code_expired")).toContain("nuevo");
    expect(commandErrorMessage("fr", "code_expired")).toContain("nouveau");
    expect(commandErrorMessage("pt-BR", "code_expired")).toContain("novo");
    expect(commandErrorMessage("en", "scoped_word_filter_blocked")).toContain("Change the words");
    expect(commandErrorMessage("tr", "scoped_word_filter_blocked")).toContain("Kelimeleri değiştir");
    expect(commandErrorMessage("de", "scoped_word_filter_blocked")).toContain("Ändere die Wörter");
    expect(commandErrorMessage("es", "scoped_word_filter_blocked")).toContain("Cambia las palabras");
    expect(commandErrorMessage("fr", "scoped_word_filter_blocked")).toContain("Change les mots");
    expect(commandErrorMessage("pt-BR", "scoped_word_filter_blocked")).toContain("Mude as palavras");
    expect(commandErrorMessage("en", "dm_attachment_not_downloaded")).toContain("Download");
    expect(commandErrorMessage("tr", "permission_denied")).toContain("izin ver");
    expect(commandErrorMessage("de", "permission_denied")).toContain("Erlaube");
    expect(commandErrorMessage("es", "permission_denied")).toContain("Permítelo");
    expect(commandErrorMessage("fr", "permission_denied")).toContain("Autorise");
    expect(commandErrorMessage("pt-BR", "permission_denied")).toContain("Permita");
  });

  it("does not infer permission loss, successful rollback or an ended call from broad failures", () => {
    for (const code of ["scoped_rejected", "dm_call_unavailable", "account_export_write_failed", "account_export_waiting_unlock", "deadhand_failed"]) {
      expect(presentCommandError("en", code).detailCode).toBe(code);
      expect(commandErrorMessage("en", code)).not.toMatch(/permission|Nothing.*changed|unchanged|ended/);
    }
    expect(commandErrorMessage("en", "account_export_waiting_unlock")).not.toContain("is locked");
    expect(commandErrorMessage("en", "dm_call_invalid_id")).not.toContain("ended");
    expect(commandErrorMessage("en", "scoped_not_member")).not.toContain("You are");
  });

  it("routes each feature's code-based error adapters through the same contract", () => {
    for (const [locale, catalog] of [["en", enCatalog], ["tr", trCatalog]] as const) {
      const adapters = [catalog.people.error, catalog.people.relationshipError, catalog.devices.error,
        catalog.onboarding.error, catalog.lock.refusal, catalog.deadhand.refusal, catalog.calls.errorMessage,
        catalog.dmFiles.errorMessage, catalog.dmFiles.sendFailed, catalog.scopedSpaces.errorMessage,
        catalog.spaceManage.errorMessage, catalog.messages.sendFailed, catalog.messages.changeError,
        catalog.messages.reactionError, catalog.messages.historyFailed, catalog.messages.historyRefreshFailed,
        catalog.messages.olderFailed, catalog.messages.controlFailed, catalog.profile.saveFailed,
        catalog.photos.saveError, catalog.activity.error, catalog.activity.actionError, catalog.network.refusal,
        catalog.settings.error, catalog.settings.accountBackupFailed, catalog.settings.accountBackupImportFailed,
        catalog.settings.accountBackupBuddyFailed, catalog.recovery.wordsSaveFailed, catalog.recovery.freshStartFailed,
        catalog.recovery.startOverFailed, catalog.recovery.restoreBackupFailed, catalog.diagnostics.saveLogsFailed,
        catalog.screenShare.watchFailure, catalog.inviteFlow.sending.failure, catalog.voice.actionError,
        catalog.home.refreshFailed, catalog.home.recentActivityFailed, catalog.shell.switcher.leaveFailed];
      for (const code of ["future_command_error"]) {
        for (const adapter of adapters) expect(adapter(code)).toBe(commandErrorMessage(locale, code));
        expect(catalog.mailbox.refusal(code, null)).toBe(commandErrorMessage(locale, code));
        expect(catalog.screenShare.startFailure("backend", code)).toBe(commandErrorMessage(locale, code));
        const copy = commandErrorMessage(locale, code);
        expect(catalog.scopedSpaces.sendFailed(copy)).toBe(copy);
        expect(catalog.scopedSpaces.settingSaveFailed(copy)).toBe(copy);
      }
    }
  });

  it("keeps command codes in nested network-test and server-link failures", () => {
    for (const [locale, catalog] of [["en", enCatalog], ["tr", trCatalog]] as const) {
      expect(catalog.network.testFailed("unavailable", "future_relay_error")).toBe(commandErrorMessage(locale, "future_relay_error"));
      expect(catalog.mailbox.testFailed("unavailable", "future_mailbox_error")).toBe(commandErrorMessage(locale, "future_mailbox_error"));
      expect(catalog.network.serverLinkError("future_server_error")).toBe(commandErrorMessage(locale, "future_server_error"));
      expect(catalog.network.serverLinkError("version")).toBe(commandErrorMessage(locale, "server_link_version", "network.serverLinkError"));
    }
    expect(serverLinkErrorCode("malformed")).toBe("server_link_malformed");
    expect(serverLinkErrorCode("DeviceUnavailable")).toBe("backend_unavailable");
  });

  it("preserves contextual refusals and placeholders in every locale", () => {
    const confirmation = {
      en: "type the confirmation",
      tr: "onay ifadesini",
      de: "gib die Bestätigung ein",
      es: "escribe la confirmación",
      fr: "saisis la confirmation",
      "pt-BR": "digite a confirmação",
    } as const;
    for (const locale of supportedLocales) {
      expect(commandErrorMessage(locale, "mailbox_settings_in_use", "mailbox.refusal"), locale)
        .toContain(confirmation[locale]);
      expect(commandErrorMessage(locale, "app_locked", "lock.refusal"), locale)
        .not.toBe(presentCommandError(locale, "app_locked").message);
      expect(commandErrorMessage(locale, "relay_test_unreachable", "network.serverRelayFailed", "relay.example"), locale)
        .toContain("relay.example");
      expect(commandErrorMessage(locale, "relay_test_unreachable", "network.serverRelayFailed", "relay.example"), locale)
        .not.toContain("{host}");
      expect(commandErrorMessage(locale, "future_relay_error", "network.serverRelayFailed", "relay.example"), locale)
        .toContain("future_relay_error");
    }
    expect(enCatalog.mailbox.refusal("mailbox_settings_in_use", null)).toContain("type the confirmation");
    expect(trCatalog.mailbox.refusal("mailbox_settings_in_use", null)).toContain("onay ifadesini");
    expect(enCatalog.mailbox.refusal("app_locked", null)).toContain("Unlock it");
    expect(trCatalog.mailbox.refusal("app_locked", null)).toContain("Kilidi");
    expect(enCatalog.network.serverRelayFailed("relay.example", "unreachable")).toBe("Relay relay.example didn't answer.");
    expect(trCatalog.network.serverRelayFailed("relay.example", "unreachable")).toBe("relay.example aktarma sunucusu yanıt vermedi.");
    expect(enCatalog.network.serverRelayFailed("relay.example", "unavailable", "future_relay_error")).toContain("Detail code: future_relay_error");
    expect(enCatalog.lock.refusal("app_password_wrong")).toBe("That password is not right.");
    expect(enCatalog.dmFiles.errorMessage("space_attachment_selection_full")).toContain("8");
    expect(enCatalog.spaceManage.errorMessage("call_not_ended")).toBe(enCatalog.calls.endFailed);
    expect(enCatalog.scopedSpaces.sendFailed(commandErrorMessage("en", "future_command_error")))
      .toBe(commandErrorMessage("en", "future_command_error"));
  });
});
