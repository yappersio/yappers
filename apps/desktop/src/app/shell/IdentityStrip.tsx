// Identity strip: avatar, name and chosen status form one profile action.
// Friend code, the per-device presence menu, Lock and Settings stay separate.
// The menu reads/writes the same presenceSettingsStore as Settings > Privacy;
// network down, invisible and shown online remain distinct.

import { Plus, Settings } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router";

import type { ProfileSnapshot } from "../../bridge/backend";
import { AccountAvatar } from "../../features/accounts/AccountAvatar";
import {
  accountLabel,
  addAccount,
  switchToAccount,
} from "../../features/accounts/accountActions";
import { loadAccounts, useAccounts } from "../../features/accounts/accountsStore";
import { LockButton } from "../../features/lock/LockButton";
import {
  currentFriendCodes,
  useCurrentFriendCode,
  type CurrentFriendCodeEntry,
} from "../../features/people/currentFriendCodeStore";
import { friendCodeMasked, useFriendCodeMasked } from "../../features/people/friendCodeMask";
import { useI18n } from "../../i18n/I18nProvider";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { HubMenu } from "../../shared/ui/primitive/HubMenu";
import type { HubMenuEntry } from "../../shared/ui/primitive/HubMenu";
import { presenceSettingsStore, usePresenceSettings } from "../../features/settings/presenceSettingsStore";
import type { PresenceSettings } from "../../bridge/scopedPresenceBridge";
import { identityPresence, identityPresenceMenu } from "./identityPresence";
import { buildSettingsRoute, productLocationState } from "../router/routeDescriptors";
import { copyIdentityFriendCode } from "./identityFriendCodeActions";
import { isMobileRuntime } from "../../shared/platform/mobileRuntime";

export interface IdentityStripProps {
  accountId: string;
  profile: ProfileSnapshot | null;
  /** Whether this device's network runs (the presence square); `null` while unknown. */
  online: boolean | null;
}

/** A stable third line; a masked view has no code in text, accessible names or attributes. */
export function IdentityFriendCodeControl({ entry, masked, copying = false, onAction }: {
  entry: CurrentFriendCodeEntry | null; masked: boolean; copying?: boolean; onAction(): void;
}) {
  const { messages } = useI18n();
  const text = messages.shell.identity;
  const code = !masked && entry?.phase === "ready" ? entry.code : null;
  const busy = entry === null || entry.phase === "loading" || entry.phase === "creating" || copying;
  const label = masked ? text.friendCodeHidden : code !== null ? code :
    entry === null || entry.phase === "loading" ? text.loadingFriendCode :
    entry.phase === "creating" ? text.gettingFriendCode :
    entry.phase === "failed" && entry.action === "peek" ? text.retryFriendCode :
    text.getFriendCode;
  // Masked, the line keeps its height and says nothing; only a screen reader hears why.
  if (masked) {
    return <span data-scope="identity-strip" data-part="friend-code" data-state="masked" data-type="meta"
      className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-friend-code"
    >
      <span className="hub-visually-hidden">{text.friendCodeHidden}</span>
    </span>;
  }
  return <button type="button" data-scope="identity-strip" data-part="friend-code"
    data-state={masked ? "masked" : copying ? "copying" : entry?.phase === "ready" && code === null
      ? "absent" : entry?.phase ?? "loading"}
    data-type="meta" data-truncate="" translate={code === null ? undefined : "no"}
    disabled={masked || busy} aria-busy={!masked && busy ? true : undefined}
    aria-label={code === null ? label : copying ? text.copyingFriendCode : text.copyFriendCode(code)}
    onClick={onAction}
    className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-friend-code"
  >
    {label}
  </button>;
}

export function IdentityStrip({ accountId, profile, online }: IdentityStripProps) {
  const { locale, messages } = useI18n();
  const navigate = useNavigate();
  const confirm = useConfirm();
  const text = messages.shell.identity;
  const accountText = messages.accounts;
  const accounts = useAccounts();
  const entry = useCurrentFriendCode(accountId);
  const masked = useFriendCodeMasked();
  const [copying, setCopying] = useState(false);
  useEffect(() => {
    void loadAccounts();
  }, []);
  const settings = usePresenceSettings((state) => state.pending ?? state.settings);
  const presencePhase = usePresenceSettings((state) => state.phase);
  const saveFailure = usePresenceSettings((state) => state.saveFailure);
  // Each account adoption has a different owner, including A → B → A.
  const presenceOwner = useMemo(() => ({ live: false, feedback: false }), [accountId]);
  const presenceFeedback = useRef(messages.presence.settings);
  presenceFeedback.current = messages.presence.settings;
  useEffect(() => {
    presenceOwner.live = true;
    const unsubscribe = presenceSettingsStore.subscribe((state, previous) => {
      if (!presenceOwner.live || activeAccount.current !== accountId || !presenceOwner.feedback) return;
      // Failure can atomically clear pending: deliver it before terminal disarm.
      if (state.saveFailure !== null && state.saveFailure !== previous.saveFailure) {
        presenceOwner.feedback = false;
        const feedback = presenceFeedback.current;
        toast.show({ tone: state.saveFailure === "applied" ? "warning" : "danger",
          title: feedback.saveFailedTitle,
          description: state.saveFailure === "applied" ? feedback.saveFailedApplied :
            state.saveFailure === "unchanged" ? feedback.saveFailedUnchanged : feedback.saveFailedUnknown,
          dedupeKey: "shell:presence-save", owner: "shell" });
        return;
      }
      // One shared coalesced device cohort, not an individual request ticket.
      if (previous.pending !== null && state.pending === null) presenceOwner.feedback = false;
    });
    void presenceSettingsStore.getState().load();
    return () => { presenceOwner.live = false; presenceOwner.feedback = false; unsubscribe(); };
  }, [presenceOwner, accountId]);
  const busy = useRef(false);
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  const activeAccount = useRef(accountId);
  activeAccount.current = accountId;
  const readCode = () => {
    const current = currentFriendCodes.store.getState().entry;
    return { accountId: mounted.current ? activeAccount.current : "", sharing: friendCodeMasked(),
      code: current?.accountId === accountId && current.phase === "ready" ? current.code : null };
  };
  const codeAction = () => {
    if (busy.current || readCode().sharing || activeAccount.current !== accountId) return;
    const current = currentFriendCodes.store.getState().entry;
    if (current?.accountId !== accountId) return;
    if (current.phase === "ready" && current.code !== null) {
      busy.current = true;
      setCopying(true);
      void currentFriendCodes.read(accountId, true).then(() => {
        const fresh = readCode();
        return !presenceOwner.live || fresh.code === null ? "stale" as const : copyIdentityFriendCode(accountId, fresh.code, readCode);
      }).then((result) => {
        if (result !== "stale") toast.show({ tone: result === "copied" ? "positive" : "warning",
          title: result === "copied" ? text.friendCodeCopied : text.friendCodeCopyFailed,
          dedupeKey: "shell:friend-code-copy", owner: "shell" });
      }).finally(() => { busy.current = false; setCopying(false); });
    } else if (current.phase === "failed" && current.action === "peek") {
      void currentFriendCodes.read(accountId, true);
    } else if (current.phase === "ready" || current.phase === "failed") {
      void currentFriendCodes.get(accountId, () => mounted.current && activeAccount.current === accountId &&
        !friendCodeMasked()).then((result) => {
        if (result === "failed" && mounted.current && activeAccount.current === accountId &&
          !friendCodeMasked()) toast.show({ tone: "warning",
          title: text.friendCodeGetFailed, dedupeKey: "shell:friend-code-create", owner: "shell" });
      });
    }
  };
  const name = profile?.displayName ?? null;
  const secondary = profile?.status ?? text.thisDevice;
  const shownName = name ?? text.noProfile;
  const accountRows: HubMenuEntry[] = (accounts.entries ?? []).length > 1
    ? [{
        kind: "group",
        id: "switcher-accounts",
        items: (accounts.entries ?? []).map((row): HubMenuEntry => ({
          kind: "checkbox",
          id: `account-${row.slot}`,
          label: accountLabel(row, accountText),
          description: row.state === "attention" ? accountText.row.attention
            : row.state === "setup" ? accountText.row.setup
            : row.pushWaiting ? accountText.row.pushWaiting : undefined,
          icon: <AccountAvatar entry={row} name={accountLabel(row, accountText)} />,
          checked: row.active,
          onCheckedChange: (checked) => {
            if (checked) void switchToAccount(row, confirm, accountText, locale);
          },
        })),
      }]
    : [];
  const accountMenu: HubMenuEntry[] = [
    ...accountRows,
    {
      id: "add-account",
      label: accountText.menu.add,
      icon: <Plus size={16} aria-hidden="true" />,
      onSelect: () => addAccount(accountText, locale),
    },
    {
      id: "manage-accounts",
      label: accountText.menu.manage,
      icon: <Settings size={15} aria-hidden="true" />,
      onSelect: () => navigate(buildSettingsRoute("accounts"), {
        state: productLocationState(accountId),
      }),
    },
  ];
  return (
    <section data-scope="identity-strip" data-part="root" aria-label={text.label}
      className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-root"
    >
      <HubMenu
        label={accountText.menu.switch}
        items={accountMenu}
        trigger={{
          kind: "custom",
          render: (props) => (
            <button {...props} type="button" data-scope="identity-strip" data-part="profile"
              data-account-menu-trigger="" aria-label={accountText.menu.switch}
              className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-profile"
            >
              <HubAvatar seed={accountId} name={name ?? ""} size="md" standalone={false} />
              <span data-scope="identity-strip" data-part="text"
                className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-text"
              >
                <span
                  data-scope="identity-strip"
                  data-part="name"
                  data-type="author"
                  data-truncate=""
                  data-user-text={name === null ? undefined : ""}
                  className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-name"
                >
                  {shownName}
                </span>
                <span
                  data-scope="identity-strip"
                  data-part="secondary"
                  data-type="meta"
                  data-truncate=""
                  data-user-text={profile?.status == null ? undefined : ""}
                  className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-secondary"
                >
                  {secondary}
                </span>
              </span>
            </button>
          ),
        }}
      />
      <IdentityStatusControl online={online} settings={settings} uncertain={saveFailure === "unknown"}
        loading={presencePhase === "idle" || presencePhase === "loading"}
        error={(presencePhase === "error" && settings === null) || saveFailure === "unknown"}
        onChange={(patch) => {
          if (!presenceOwner.live || !mounted.current || activeAccount.current !== accountId) return;
          const current = presenceSettingsStore.getState();
          const base = current.pending ?? current.settings;
          if (base === null || patch.shareStatus === undefined || patch.shareStatus === base.shareStatus) return;
          presenceOwner.feedback = true;
          current.update(patch);
        }}
        onRetry={() => {
          if (presenceOwner.live && mounted.current && activeAccount.current === accountId) {
            void presenceSettingsStore.getState().load();
          }
        }} />
      <IdentityFriendCodeControl entry={entry} masked={masked} copying={copying} onAction={codeAction} />
      <div data-scope="identity-strip" data-part="actions"
        className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-actions"
      >
        <LockButton />
        <HubIconButton
          size="sm"
          label={text.settings}
          icon={<Settings size={15} aria-hidden="true" />}
          onClick={() =>
            void navigate(buildSettingsRoute("profile"), { state: productLocationState(accountId) })
          }
        />
      </div>
    </section>
  );
}

/** A sibling control: clicking the dot cannot dispatch the profile or friend-code action. */
export function IdentityStatusControl({ online, settings, loading, error, uncertain = false, onChange, onRetry }: {
  online: boolean | null; settings: PresenceSettings | null; loading: boolean; error: boolean; uncertain?: boolean;
  onChange(patch: Partial<PresenceSettings>): void; onRetry(): void;
}) {
  const { messages } = useI18n();
  const text = messages.shell.identity;
  const presence = identityPresence(online, settings, uncertain, loading);
  const stateLabel = presence === "online" ? text.online : presence === "invisible" ? text.appearOffline :
    presence === "offline" ? text.offline : text.statusUnknown;
  return <HubMenu label={text.changeStatus(stateLabel)}
    items={identityPresenceMenu(text, settings, onChange, error ? onRetry : undefined)}
    trigger={{ kind: "custom", render: (props) => <button {...props}
      aria-label={text.changeStatus(stateLabel)} aria-busy={loading || undefined}
      data-scope="identity-strip" data-part="status-control" data-presence={presence}
      className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-status-control"
    >
      <span data-scope="identity-strip" data-part="presence" data-presence={presence} aria-hidden="true"
        className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-presence" />
      {isMobileRuntime() && <span className="mobile-identity-status-label" aria-hidden="true">{stateLabel}</span>}
    </button> }} />;
}
