import { describe, expect, it } from "vitest";
import { enCatalog } from "./catalogs/en";
import { trCatalog } from "./catalogs/tr";
import { classifiedCommandCodes, commandErrorMessage, presentCommandError, serverLinkErrorCode, unclassifiedCommandCodes } from "./commandErrors";

describe("EN/TR command error presentation", () => {
  it("names the join-link capacity and recovery action in both locales", () => {
    expect(commandErrorMessage("en", "scoped_join_links_full", "scopedSpaces.errorMessage"))
      .toMatch(/64 active links.*Revoke/);
    expect(commandErrorMessage("tr", "scoped_join_links_full", "scopedSpaces.errorMessage"))
      .toMatch(/64 etkin bağlantı.*iptal et/);
  });
  it("gives classified codes short human copy in both languages without code or debug text", () => {
    expect(classifiedCommandCodes.length).toBeGreaterThan(180);
    for (const code of classifiedCommandCodes) {
      const en = presentCommandError("en", code), tr = presentCommandError("tr", code);
      expect(en.detailCode, code).toBeNull();
      expect(tr.detailCode, code).toBeNull();
      expect(en.message, code).not.toBe(tr.message);
      for (const { message } of [en, tr]) {
        expect(message.length, code).toBeLessThan(185);
        if (code.includes("_")) expect(message, code).not.toContain(code);
        expect(message, code).not.toMatch(/::|\{.*\}|[a-z]+_[a-z]+/);
      }
    }
  });

  it("gives every unknown/coarse code exactly the same generic message and a safe detail code", () => {
    for (const locale of ["en", "tr"] as const) {
      const generic = presentCommandError(locale, "future_code").message;
      for (const code of [...unclassifiedCommandCodes, "future_code", "another_future_code"]) {
        expect(presentCommandError(locale, code)).toEqual({ message: generic, detailCode: code });
        expect(commandErrorMessage(locale, code)).toContain(code);
      }
      for (const value of [null, undefined, "Rejected { path: C:\\secret }", { code: "scoped_rejected" }, 5]) {
        expect(presentCommandError(locale, value)).toEqual({ message: generic, detailCode: "backend_unavailable" });
        expect(commandErrorMessage(locale, value)).not.toContain("secret");
      }
    }
  });

  it("keeps important recovery actions precise", () => {
    for (const locale of ["en", "tr"] as const) {
      expect(commandErrorMessage(locale, "account_restore_device_limit", "recovery.restoreReason"))
        .toBe(presentCommandError(locale, "account_restore_device_limit").message);
    }
    expect(presentCommandError("en", "account_restore_device_limit").message).toContain("Remove a device on another device");
    expect(presentCommandError("tr", "account_restore_device_limit").message).toContain("tekrar dene");
    expect(commandErrorMessage("en", "app_locked")).toContain("Unlock");
    expect(commandErrorMessage("tr", "app_locked")).toContain("Kilidi açıp");
    expect(commandErrorMessage("en", "code_expired")).toContain("new one");
    expect(commandErrorMessage("tr", "code_expired")).toContain("Yeni bir kod");
    expect(commandErrorMessage("en", "scoped_word_filter_blocked")).toContain("Change the words");
    expect(commandErrorMessage("tr", "scoped_word_filter_blocked")).toContain("Kelimeleri değiştir");
    expect(commandErrorMessage("en", "dm_attachment_not_downloaded")).toContain("Download");
    expect(commandErrorMessage("tr", "permission_denied")).toContain("izin ver");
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

  it("preserves current contextual refusals in EN and TR", () => {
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
