import { Hash, Volume2 } from "lucide-react";
import { useEffect, useRef, useState, type RefObject } from "react";
import { useNavigate } from "react-router";

import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { SCOPED_CHANNEL_TYPES, type ScopedChannelType, type ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog } from "../../shared/ui/overlay/HubFormDialog";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import { ScopedChannelAccessFields } from "./ScopedChannelAccessFields";
import { scopedChannelAccessChoice, scopedGranteeKey, type ScopedChannelAccessKind } from "./scopedChannelAccessModel";
import { createScopedChannelAction } from "./scopedSpaceActions";
import { fetchScopedSpaceMembers, fetchScopedSpaceRoles } from "./scopedSpaceQueries";
import { scopedMembersKey, scopedRolesKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";

const NO_GRANTEES: readonly ScopedChannelGrantee[] = [];
const CHANNEL_NAME_MAX = 200;

/**
 * Create channel (design-system 10.7, md): the name; the channel type as
 * choice cards (Text, "Messages and files"; Voice, "Talk live"), chosen for
 * good; the access as choice cards with the grantee checklist
 * (`ScopedChannelAccessFields`). The Space's members and roles are fetched
 * when the dialog opens, for the checklist. The dialog closes, and a new
 * text channel opens, only once the backend confirms the creation; a typed
 * refusal shows in the feedback slot. A new voice channel is not opened: it
 * appears in the list, where one click joins it.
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
  const text = messages.scopedSpaces;
  const navigate = useNavigate();
  const [name, setName] = useState("");
  const [channelType, setChannelType] = useState<ScopedChannelType>("text");
  const [kind, setKind] = useState<ScopedChannelAccessKind>("open");
  const [chosen, setChosen] = useState<readonly ScopedChannelGrantee[]>(NO_GRANTEES);
  const [nameError, setNameError] = useState<string | null>(null);
  const nameRef = useRef<HTMLInputElement>(null);
  const membersEntry = useScopedSpaceQuery(accountId, scopedMembersKey(spaceId));
  const rolesEntry = useScopedSpaceQuery(accountId, scopedRolesKey(spaceId));
  const members = membersEntry?.kind === "members" ? membersEntry.members : [];
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : [];
  const loading =
    membersEntry === null ||
    rolesEntry === null ||
    membersEntry.status === "loading" ||
    rolesEntry.status === "loading";

  useEffect(() => {
    if (!open) return;
    setName("");
    setChannelType("text");
    setKind("open");
    setChosen(NO_GRANTEES);
    setNameError(null);
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId);
    void fetchScopedSpaceRoles(scopedSpaceQueryStore, spaceId);
  }, [open, spaceId]);

  function toggle(grantee: ScopedChannelGrantee, checked: boolean) {
    const key = scopedGranteeKey(grantee);
    setChosen((current) => {
      const without = current.filter((candidate) => scopedGranteeKey(candidate) !== key);
      return checked ? [...without, grantee] : without;
    });
  }

  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={text.createChannelDialogTitle}
      size="md"
      initialFocus={nameRef}
      dirty={name.length > 0 || channelType !== "text" || kind !== "open" || chosen.length > 0}
      submitLabel={text.create}
      feedback={null}
      onSubmit={async () => {
        const trimmed = name.trim();
        if (trimmed.length === 0) {
          setNameError(text.channelNameRequired);
          return;
        }
        setNameError(null);
        const result = await createScopedChannelAction(
          scopedSpaceQueryStore,
          spaceId,
          trimmed,
          scopedChannelAccessChoice(kind, kind === "open" ? NO_GRANTEES : chosen),
          channelType,
        );
        if (!result.ok) return { ok: false, message: text.errorMessage(result.errorCode) };
        onClose();
        if (channelType === "text") {
          void navigate(buildSpaceChannelRoute(spaceId, result.channelId), { state: productLocationState(accountId) });
        }
        return { ok: true };
      }}
    >
      <ScopedCreateChannelFields
        name={name}
        onNameChange={(next) => {
          setName(next);
          if (nameError !== null) setNameError(null);
        }}
        nameError={nameError}
        nameRef={nameRef}
        channelType={channelType}
        onChannelTypeChange={setChannelType}
        kind={kind}
        onKindChange={setKind}
        chosen={chosen}
        onToggle={toggle}
        members={members}
        roles={roles}
        loading={loading}
      />
    </HubFormDialog>
  );
}

/**
 * The create-channel form's fields, presentational (the dialog holds the
 * state): the name, the channel type as choice cards and the access fields.
 */
export function ScopedCreateChannelFields({
  name,
  onNameChange,
  nameError,
  nameRef,
  channelType,
  onChannelTypeChange,
  kind,
  onKindChange,
  chosen,
  onToggle,
  members,
  roles,
  loading,
}: {
  name: string;
  onNameChange(name: string): void;
  nameError: string | null;
  nameRef?: RefObject<HTMLInputElement | null>;
  channelType: ScopedChannelType;
  onChannelTypeChange(type: ScopedChannelType): void;
  kind: ScopedChannelAccessKind;
  onKindChange(kind: ScopedChannelAccessKind): void;
  chosen: readonly ScopedChannelGrantee[];
  onToggle(grantee: ScopedChannelGrantee, checked: boolean): void;
  members: readonly ScopedSpaceMember[];
  roles: readonly ScopedRoleSummary[];
  loading: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  return (
    <div data-scope="space-create-channel" data-part="fields">
      <HubField label={text.channelNameLabel} error={nameError} messageLines={2} required>
        <HubTextField
          ref={nameRef}
          value={name}
          maxLength={CHANNEL_NAME_MAX}
          onChange={(event) => onNameChange(event.target.value)}
        />
      </HubField>
      <HubChoiceCards
        variant="compact"
        legend={text.channelTypeLegend}
        value={channelType}
        debounceMs={0}
        onValueChange={(value) => {
          const next = SCOPED_CHANNEL_TYPES.find((candidate) => candidate === value);
          if (next !== undefined) onChannelTypeChange(next);
        }}
        options={SCOPED_CHANNEL_TYPES.map((candidate) => ({
          value: candidate,
          label: text.channelTypeLabel(candidate),
          description: text.channelTypeDescription(candidate),
          preview:
            candidate === "text" ? <Hash aria-hidden="true" size={20} /> : <Volume2 aria-hidden="true" size={20} />,
        }))}
      />
      <ScopedChannelAccessFields
        kind={kind}
        chosen={chosen}
        members={members}
        roles={roles}
        loading={loading}
        disabled={false}
        onKindChange={onKindChange}
        onToggle={onToggle}
      />
    </div>
  );
}
