import { Hash, Volume2 } from "lucide-react";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { useNavigate } from "react-router";

import {
  buildSpaceChannelRoute,
  productLocationState,
} from "../../app/router/routeDescriptors";
import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import { SCOPED_CHANNEL_TYPES, type ScopedChannelType } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";

import { ScopedChannelAccessFields } from "./ScopedChannelAccessFields";
import {
  scopedChannelAccessChoice,
  scopedGranteeKey,
  type ScopedChannelAccessKind,
} from "./scopedChannelAccessModel";
import { createScopedChannelAction } from "./scopedSpaceActions";
import { fetchScopedSpaceMembers, fetchScopedSpaceRoles } from "./scopedSpaceQueries";
import { scopedMembersKey, scopedRolesKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";

const NO_GRANTEES: readonly ScopedChannelGrantee[] = [];

/**
 * Create a channel (ADR 0055 plan slice S7b2b; access added in S36c, owner
 * decisions 32 and 34): its name and who may use it --
 * `ScopedChannelAccessFields`' open, private or announcement choice, with the
 * members and roles picked for the latter two. The Space's members and roles
 * are fetched when the dialog opens, for the picker. A native `<dialog>` like
 * `ScopedNameDialog.tsx`, which this replaced for channels: it closes, and the
 * route moves to the new channel, only once the backend confirms the
 * creation; a typed refusal shows in place. Escape does nothing while the
 * creation runs.
 *
 * Plan slice V9: the channel is text or voice, a choice made here for good.
 * A new voice channel is not opened -- it has no timeline -- and appears in
 * the sidebar, where one click joins it.
 */
export function ScopedCreateChannelDialog({
  accountId,
  spaceId,
  open,
  onClose,
}: {
  accountId: string;
  spaceId: string;
  open: boolean;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const idPrefix = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [name, setName] = useState("");
  const [channelType, setChannelType] = useState<ScopedChannelType>("text");
  const [kind, setKind] = useState<ScopedChannelAccessKind>("open");
  const [chosen, setChosen] = useState<readonly ScopedChannelGrantee[]>(NO_GRANTEES);
  const [busy, setBusy] = useState(false);
  const [nameError, setNameError] = useState<string | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);
  const membersEntry = useScopedSpaceQuery(accountId, scopedMembersKey(spaceId));
  const rolesEntry = useScopedSpaceQuery(accountId, scopedRolesKey(spaceId));
  const members = membersEntry?.kind === "members" ? membersEntry.members : [];
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : [];
  const loading =
    membersEntry === null ||
    rolesEntry === null ||
    membersEntry.status === "loading" ||
    rolesEntry.status === "loading";
  const text = messages.scopedSpaces;

  useEffect(() => {
    if (!open) return;
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId);
    void fetchScopedSpaceRoles(scopedSpaceQueryStore, spaceId);
  }, [open, spaceId]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (dialog === null) return;
    if (open && !dialog.open) dialog.showModal();
    if (!open && dialog.open) dialog.close();
  }, [open]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (dialog === null) return;
    function handleClose() {
      setName("");
      setChannelType("text");
      setKind("open");
      setChosen(NO_GRANTEES);
      setBusy(false);
      setNameError(null);
      setErrorCode(null);
      onClose();
    }
    dialog.addEventListener("close", handleClose);
    return () => dialog.removeEventListener("close", handleClose);
  }, [onClose]);

  function toggle(grantee: ScopedChannelGrantee, checked: boolean) {
    const key = scopedGranteeKey(grantee);
    setChosen((current) => {
      const without = current.filter((candidate) => scopedGranteeKey(candidate) !== key);
      return checked ? [...without, grantee] : without;
    });
  }

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const trimmed = name.trim();
    if (trimmed.length === 0) {
      setNameError(text.channelNameRequired);
      return;
    }
    setBusy(true);
    setNameError(null);
    setErrorCode(null);
    const result = await createScopedChannelAction(
      scopedSpaceQueryStore,
      spaceId,
      trimmed,
      scopedChannelAccessChoice(kind, kind === "open" ? NO_GRANTEES : chosen),
      channelType,
    );
    setBusy(false);
    if (!result.ok) {
      setErrorCode(result.errorCode);
      return;
    }
    dialogRef.current?.close();
    if (channelType === "voice") return;
    void navigate(buildSpaceChannelRoute(spaceId, result.channelId), {
      state: productLocationState(accountId),
    });
  }

  return (
    <dialog
      ref={dialogRef}
      className="scoped-name-dialog scoped-create-channel-dialog"
      aria-labelledby={`${idPrefix}-title`}
      onCancel={(event) => {
        if (busy) event.preventDefault();
      }}
    >
      <form onSubmit={(event) => void handleSubmit(event)}>
        <h2 id={`${idPrefix}-title`}>{text.createChannelDialogTitle}</h2>
        <HubField label={text.channelNameLabel} error={nameError}>
          <input
            type="text"
            value={name}
            maxLength={200}
            disabled={busy}
            autoFocus
            onChange={(event) => setName(event.target.value)}
          />
        </HubField>
        <fieldset className="scoped-channel-access-kinds" disabled={busy}>
          <legend>{text.channelTypeLegend}</legend>
          {SCOPED_CHANNEL_TYPES.map((candidate) => (
            <label key={candidate} className="scoped-channel-access-kind">
              <input
                type="radio"
                name={`${idPrefix}-type`}
                value={candidate}
                checked={channelType === candidate}
                aria-describedby={`${idPrefix}-${candidate}-hint`}
                onChange={() => setChannelType(candidate)}
              />
              <span className="scoped-channel-access-kind-label">
                {candidate === "text" ? (
                  <Hash aria-hidden="true" size={14} />
                ) : (
                  <Volume2 aria-hidden="true" size={14} />
                )}
                {text.channelTypeLabel(candidate)}
              </span>
              <span
                id={`${idPrefix}-${candidate}-hint`}
                className="scoped-channel-access-kind-hint"
              >
                {text.channelTypeDescription(candidate)}
              </span>
            </label>
          ))}
        </fieldset>
        <ScopedChannelAccessFields
          kind={kind}
          chosen={chosen}
          members={members}
          roles={roles}
          loading={loading}
          disabled={busy}
          onKindChange={setKind}
          onToggle={toggle}
        />
        {errorCode !== null && (
          <p className="scoped-create-channel-error" role="alert">
            {text.errorMessage(errorCode)}
          </p>
        )}
        <div className="scoped-name-dialog-actions">
          <HubButton
            type="button"
            variant="quiet"
            disabled={busy}
            onClick={() => dialogRef.current?.close()}
          >
            {text.cancel}
          </HubButton>
          <HubButton type="submit" variant="primary" busy={busy}>
            {busy ? text.creating : text.create}
          </HubButton>
        </div>
      </form>
    </dialog>
  );
}
