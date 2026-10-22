// Settings > Privacy > Panic and deadhand (test round 1, T44; Briar's panic button, GrapheneOS's duress
// PIN and Telegram's "delete my account if away for" are the models). One group says what a wipe does
// and does not reach, in plain words; then one group per trigger -- the panic shortcut, the duress
// password and the inactivity wipe -- each a switch with its current setting and a Change button. The
// whole pack is off until an app password exists (T30): the group says why, a switch tapped then
// says it again as a toast that offers to set the password (owner, 2026-10-22), and removing the
// password turns every trigger off (the backend does it, and the status event says so).
//
// The setting is a fact of this device (the status the backend reports), so these groups follow the
// deadhand store and change as it does -- a change that lands from anywhere. Turning a trigger on,
// changing it and turning it off happen in `DeadhandDialog`, which asks for the app password and, for
// a turn-on, the recovery words first.

import { useEffect, useRef, useState } from "react";

import type { DeadhandStatus } from "../../bridge/deadhandBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubKbd } from "../../shared/ui/primitive/HubKbd";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";
import { toast } from "../../shared/ui/overlay/toast";
import { requestSetPassword } from "../lock/LockGroup";
import { SettingsGroup, SettingsResult, SettingsRow } from "../settings/SettingsPage";
import { DeadhandDialog } from "./DeadhandDialog";
import {
  isTriggerOn,
  shortcutKeys,
  triggersAvailable,
  type DeadhandMode,
  type DeadhandTrigger,
} from "./deadhandModel";
import { panicRegistrar, refreshDeadhandStatus } from "./deadhandRuntime";
import { useDeadhandStore, type PanicShortcutState } from "./deadhandStore";

/** How long a closed dialog stays mounted: its exit plays, then the words typed in it are forgotten. */
const DIALOG_EXIT_MS = 400;

export interface DeadhandViewProps {
  /** The deadhand; `null` before it is known. */
  status: DeadhandStatus | null;
  /** The status could not be read, and none is held. */
  unreadable: boolean;
  shortcut: PanicShortcutState;
  /** What the last change earned, shown above the groups. */
  notice: string | null;
  onOpen(trigger: DeadhandTrigger, mode: DeadhandMode): void;
  onRetry(): void;
  onRetryShortcut(): void;
}

export function DeadhandView({
  status,
  unreadable,
  shortcut,
  notice,
  onOpen,
  onRetry,
  onRetryShortcut,
}: DeadhandViewProps) {
  const { localeTag, messages } = useI18n();
  const text = messages.deadhand.settings;

  if (status === null) {
    return (
      <SettingsGroup title={text.groupTitle}>
        {unreadable ? (
          <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
            <strong>{text.unreadableTitle}</strong> {text.unreadable}
            <HubButton variant="secondary" size="sm" onClick={onRetry}>
              {messages.common.retry}
            </HubButton>
          </SettingsResult>
        ) : (
          <p role="status" data-scope="settings-page" data-part="loading"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-loading"
          >
            <HubSpinner size={16} />
            {messages.common.loading}
          </p>
        )}
      </SettingsGroup>
    );
  }

  const available = triggersAvailable(status);
  const triggerTitle = { panic: text.panicTitle, duress: text.duressTitle, inactivity: text.inactivityTitle };
  /** A switch flipped: the dialog with a password, else the toast that says one is needed first. */
  const toggle = (trigger: DeadhandTrigger, on: boolean) => {
    if (available) { onOpen(trigger, on ? "on" : "off"); return; }
    toast.show({
      tone: "info",
      title: triggerTitle[trigger],
      description: text.needsPasswordFor[trigger],
      action: { label: text.setPassword, onAction: requestSetPassword },
      dedupeKey: "deadhand-needs-password",
      owner: "deadhand",
    });
  };
  // A phone has no system-wide shortcut to hold, so it offers the duress password and the
  // inactivity wipe only (#30).
  const mobile = isMobileRuntime();
  const panicOn = isTriggerOn(status, "panic");
  const duressOn = isTriggerOn(status, "duress");
  const inactivityOn = isTriggerOn(status, "inactivity");
  const dueAt =
    status.wipeDueAtMs === null
      ? null
      : new Intl.DateTimeFormat(localeTag, { dateStyle: "medium", timeStyle: "short" }).format(
          status.wipeDueAtMs,
        );

  return (
    <>
      {notice !== null && <SettingsResult tone="success">{notice}</SettingsResult>}
      <SettingsGroup title={text.groupTitle} description={mobile ? text.mobileGroupDescription : text.groupDescription}>
        {!available && (
          <HubCallout tone="info" title={text.needsPasswordTitle}>
            {text.needsPassword}
          </HubCallout>
        )}
        <HubCallout tone="warning" title={text.wipeTitle}>
          {text.wipe}
        </HubCallout>
        <p data-scope="settings-page" data-part="note" data-type="caption"
          className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note"
        >
          {text.diskNote}
        </p>
      </SettingsGroup>

      {/* A system-wide shortcut: desktop only. */}
      {!mobile && <>
      <SettingsGroup title={text.panicTitle}>
        <HubSwitch
          checked={panicOn}
          label={text.panicSwitch}
          description={text.panicDescription}
          onCheckedChange={(next) => toggle("panic", next)}
        />
        {panicOn && status.panicShortcut !== null && (
          <>
            <SettingsRow label={text.shortcutLabel}>
              <span data-scope="deadhand" data-part="value"
                className="hub-has-scope hub-scope-deadhand hub-has-part hub-part-value"
              >
                <HubKbd keys={shortcutKeys(status.panicShortcut, messages.voice)} />
                <HubButton size="sm" variant="secondary" onClick={() => onOpen("panic", "change")}>
                  {text.shortcutChange}
                </HubButton>
              </span>
            </SettingsRow>
            {shortcut === "unavailable" ? (
              <SettingsResult tone="warning" icon={<AlertIcon aria-hidden="true" size={17} />}>
                {text.shortcutUnavailable}
                <HubButton variant="secondary" size="sm" onClick={onRetryShortcut}>
                  {messages.common.retry}
                </HubButton>
              </SettingsResult>
            ) : (
              <p data-scope="settings-page" data-part="note" data-type="caption"
                className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note"
              >
                {shortcut === "starting" ? text.shortcutStarting : text.shortcutWorks}
              </p>
            )}
          </>
        )}
      </SettingsGroup>
      </>}

      <SettingsGroup title={text.duressTitle}>
        <HubSwitch
          checked={duressOn}
          label={text.duressSwitch}
          description={text.duressDescription}
          onCheckedChange={(next) => toggle("duress", next)}
        />
        {duressOn && (
          <SettingsRow label={text.duressLabel} description={text.duressIsSet}>
            <HubButton size="sm" variant="secondary" onClick={() => onOpen("duress", "change")}>
              {text.duressChange}
            </HubButton>
          </SettingsRow>
        )}
      </SettingsGroup>

      <SettingsGroup title={text.inactivityTitle}>
        <HubSwitch
          checked={inactivityOn}
          label={text.inactivitySwitch}
          description={text.inactivityDescription}
          onCheckedChange={(next) => toggle("inactivity", next)}
        />
        {inactivityOn && status.inactivityDays !== null && (
          <>
            <SettingsRow
              label={text.inactivityLabel}
              description={dueAt === null ? undefined : text.inactivityDue(dueAt)}
            >
              <span data-scope="deadhand" data-part="value"
                className="hub-has-scope hub-scope-deadhand hub-has-part hub-part-value"
              >
                <strong data-type="body">{text.inactivityOption(status.inactivityDays)}</strong>
                <HubButton size="sm" variant="secondary" onClick={() => onOpen("inactivity", "change")}>
                  {text.inactivityChange}
                </HubButton>
              </span>
            </SettingsRow>
            <p data-scope="settings-page" data-part="note" data-type="caption"
              className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-note"
            >
              {text.inactivityClock}
            </p>
          </>
        )}
      </SettingsGroup>
    </>
  );
}

interface DialogTarget {
  id: number;
  trigger: DeadhandTrigger;
  mode: DeadhandMode;
  open: boolean;
}

/** The groups on the real device: its deadhand status, and the dialog that changes it. */
export function DeadhandGroups() {
  const status = useDeadhandStore((state) => state.status);
  const unreadable = useDeadhandStore((state) => state.unreadable);
  const shortcut = useDeadhandStore((state) => state.shortcut);
  const [notice, setNotice] = useState<string | null>(null);
  const [dialog, setDialog] = useState<DialogTarget | null>(null);
  const openings = useRef(0);
  const exit = useRef<number | null>(null);

  useEffect(
    () => () => {
      if (exit.current !== null) window.clearTimeout(exit.current);
    },
    [],
  );

  function close(id: number) {
    setDialog((current) =>
      current !== null && current.id === id ? { ...current, open: false } : current,
    );
    if (exit.current !== null) window.clearTimeout(exit.current);
    exit.current = window.setTimeout(() => {
      setDialog((current) => (current !== null && current.id === id ? null : current));
    }, DIALOG_EXIT_MS);
  }

  return (
    <>
      <DeadhandView
        status={status}
        unreadable={unreadable}
        shortcut={shortcut}
        notice={notice}
        onOpen={(trigger, mode) => {
          if (exit.current !== null) window.clearTimeout(exit.current);
          setNotice(null);
          openings.current += 1;
          setDialog({ id: openings.current, trigger, mode, open: true });
        }}
        onRetry={() => void refreshDeadhandStatus()}
        onRetryShortcut={() => panicRegistrar.retry()}
      />
      {dialog !== null && status !== null && (
        <DeadhandDialog
          key={dialog.id}
          status={status}
          trigger={dialog.trigger}
          mode={dialog.mode}
          open={dialog.open}
          onClose={() => close(dialog.id)}
          onDone={setNotice}
        />
      )}
    </>
  );
}
