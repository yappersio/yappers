// Identity strip (design-system 9.7): the bottom of the nav column -- your
// avatar (generated art) with a presence square, and a button with your
// display name, a secondary line (your status text, else "This device") and
// a separate friend-code action (T65); then the lock button
// (only while an app password is set; test round 1, T30) and Settings. Mute
// and Deafen live in the voice panel above it while this device is in a voice
// channel (owner 2026-09-28: the strip no longer repeats them). The presence
// square states only what this device knows of itself: online while its
// network runs.

import { Settings } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useNavigate } from "react-router";

import type { ProfileSnapshot } from "../../bridge/backend";
import { LockButton } from "../../features/lock/LockButton";
import {
  currentFriendCodes,
  useCurrentFriendCode,
  type CurrentFriendCodeEntry,
} from "../../features/people/currentFriendCodeStore";
import { friendCodeMasked, useFriendCodeMasked } from "../../features/people/friendCodeMask";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubAvatar } from "../../shared/ui/primitive/HubAvatar";
import { HubIconButton } from "../../shared/ui/primitive/HubButton";
import { toast } from "../../shared/ui/overlay/toast";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { buildSettingsRoute, productLocationState } from "../router/routeDescriptors";
import { copyIdentityFriendCode } from "./identityFriendCodeActions";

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
  const { messages } = useI18n();
  const navigate = useNavigate();
  const openModal = useUtilityStore((state) => state.openModal);
  const text = messages.shell.identity;
  const entry = useCurrentFriendCode(accountId);
  const masked = useFriendCodeMasked();
  const [copying, setCopying] = useState(false);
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
      void copyIdentityFriendCode(accountId, current.code, readCode).then((result) => {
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
  return (
    <section data-scope="identity-strip" data-part="root" aria-label={text.label}
      className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-root"
    >
      <HubAvatar
        seed={accountId}
        name={name ?? ""}
        size="md"
        presence={online === null ? null : online ? "online" : "offline"}
      />
      {online !== null && (
        <span data-scope="identity-strip" data-part="presence-text" className="hub-visually-hidden hub-has-scope hub-scope-identity-strip hub-has-part hub-part-presence-text">
          {online ? text.online : text.offline}
        </span>
      )}
      <div data-scope="identity-strip" data-part="text"
        className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-text"
      >
        <button
          type="button"
          data-scope="identity-strip"
          data-part="profile"
          aria-label={text.editProfileOf(shownName)}
          data-focus-origin="profile-trigger"
          onClick={() =>
            void openModal({
              kind: "profile-edit",
              target: { accountId },
              origin: "profile-trigger",
            })
          }
          className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-profile"
        >
          <span
            data-scope="identity-strip"
            data-part="name"
            data-type="author"
            data-truncate=""
            lang={name === null ? undefined : userTextLang(name)}
            className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-name"
          >
            {shownName}
          </span>
          <span
            data-scope="identity-strip"
            data-part="secondary"
            data-type="meta"
            data-truncate=""
            lang={profile?.status == null ? undefined : userTextLang(secondary)}
            className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-secondary"
          >
            {secondary}
          </span>
        </button>
        <IdentityFriendCodeControl entry={entry} masked={masked} copying={copying} onAction={codeAction} />
      </div>
      <div data-scope="identity-strip" data-part="actions"
        className="hub-has-scope hub-scope-identity-strip hub-has-part hub-part-actions"
      >
        <LockButton />
        <HubIconButton
          size="sm"
          label={text.settings}
          icon={<Settings size={15} aria-hidden="true" />}
          onClick={() =>
            void navigate(buildSettingsRoute("appearance"), { state: productLocationState(accountId) })
          }
        />
      </div>
    </section>
  );
}
