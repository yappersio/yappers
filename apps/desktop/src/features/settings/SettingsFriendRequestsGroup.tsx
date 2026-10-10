import { useEffect, useState } from "react";

import {
  friendRequestSources,
  setFriendRequestSources,
  type FriendRequestSources,
} from "../../bridge/friendRequestSourcesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { AlertIcon } from "../../shared/ui/icons/HubIcons";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubSpinner } from "../../shared/ui/primitive/HubSpinner";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { SettingsGroup, SettingsResult } from "./SettingsPage";

type Phase = "loading" | "ready" | "error";

/**
 * Who may send this account a friend request, in Settings > Privacy (backlog item 7h): people
 * who have my code, and members of Spaces we share, both on by default. A change is kept at
 * once; the switch shows the choice being saved, busy, until the backend answers, and a save
 * that failed goes back to the kept setting with a note.
 */
export function SettingsFriendRequestsGroup() {
  const [phase, setPhase] = useState<Phase>("loading");
  const [sources, setSources] = useState<FriendRequestSources | null>(null);
  const [pending, setPending] = useState<FriendRequestSources | null>(null);
  const [saveFailed, setSaveFailed] = useState(false);

  function load() {
    setPhase("loading");
    friendRequestSources().then(
      (kept) => {
        setSources(kept);
        setPhase("ready");
      },
      () => setPhase("error"),
    );
  }

  useEffect(load, []);

  function change(patch: Partial<FriendRequestSources>) {
    if (sources === null || pending !== null) return;
    const next = { ...sources, ...patch };
    setPending(next);
    setSaveFailed(false);
    setFriendRequestSources(next).then(
      (kept) => {
        setSources(kept);
        setPending(null);
      },
      () => {
        setPending(null);
        setSaveFailed(true);
      },
    );
  }

  return (
    <FriendRequestsView
      phase={phase}
      shown={pending ?? sources}
      saving={pending}
      saved={sources}
      saveFailed={saveFailed}
      onChange={change}
      onRetry={load}
    />
  );
}

/** The group as it renders one state. */
export function FriendRequestsView({
  phase,
  shown,
  saving,
  saved,
  saveFailed,
  onChange,
  onRetry,
}: {
  phase: Phase;
  shown: FriendRequestSources | null;
  saving: FriendRequestSources | null;
  saved: FriendRequestSources | null;
  saveFailed: boolean;
  onChange(patch: Partial<FriendRequestSources>): void;
  onRetry(): void;
}) {
  const { messages } = useI18n();
  const text = messages.people.requestSources;
  const busy = (field: keyof FriendRequestSources) =>
    saving !== null && saved !== null && saving[field] !== saved[field];

  return (
    <>
      <SettingsGroup title={text.groupTitle} description={text.groupDescription}>
        {shown === null && phase !== "error" && (
          <p role="status" data-scope="settings-page" data-part="loading"
            className="hub-has-scope hub-scope-settings-page hub-has-part hub-part-loading"
          >
            <HubSpinner size={16} />
            {messages.common.loading}
          </p>
        )}
        {shown === null && phase === "error" && (
          <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
            <strong>{text.loadFailed}</strong>
            <HubButton variant="secondary" size="sm" onClick={onRetry}>
              {messages.common.retry}
            </HubButton>
          </SettingsResult>
        )}
        {shown !== null && (
          <>
            <HubSwitch
              checked={shown.withCode}
              busy={busy("withCode")}
              label={text.withCode}
              description={text.withCodeDescription}
              onCheckedChange={(withCode) => onChange({ withCode })}
            />
            <HubSwitch
              checked={shown.fromSpaces}
              busy={busy("fromSpaces")}
              label={text.fromSpaces}
              description={text.fromSpacesDescription}
              onCheckedChange={(fromSpaces) => onChange({ fromSpaces })}
            />
          </>
        )}
      </SettingsGroup>
      {saveFailed && (
        <SettingsResult tone="error" icon={<AlertIcon aria-hidden="true" size={17} />}>
          {text.saveFailed}
        </SettingsResult>
      )}
    </>
  );
}
