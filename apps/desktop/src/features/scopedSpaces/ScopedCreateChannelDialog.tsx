import { Hash, Volume2 } from "lucide-react";
import { useEffect, useReducer, useRef, type RefObject } from "react";
import { useNavigate } from "react-router";

import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import {
  SCOPED_CHANNEL_TYPES,
  type ScopedCategorySummary,
  type ScopedChannelType,
  type ScopedSpaceMember,
} from "../../bridge/scopedSpacesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { userTextLang } from "../../shared/theme/userTextLang";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";
import { HubField, type HubFieldControlProps } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import { ScopedChannelAccessFields } from "./ScopedChannelAccessFields";
import {
  attemptCreateChannel,
  CHANNEL_NAME_MAX_BYTES,
  CREATE_CHANNEL_START,
  createChannelReducer,
  listedCategoryId,
  type CreateChannelState,
} from "./scopedCreateChannelFlow";
import { fetchScopedSpaceMembers, fetchScopedSpaceRoles } from "./scopedSpaceQueries";
import { scopedChannelsKey, scopedMembersKey, scopedRolesKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";

const NO_CATEGORIES: readonly ScopedCategorySummary[] = [];
/** The category select's value for "no category"; a category's own value is its 64-character id. */
const NO_CATEGORY = "none";

/**
 * Create channel (design-system 10.7, md; plan slice F): the channel type as
 * choice cards (Text, "Messages and files"; Voice, "Talk live"), chosen for
 * good; the name; the category, as a select, once the Space has categories;
 * and a private switch that opens the picker of who reads and writes it
 * (`ScopedChannelAccessFields`). The Space's members and roles are fetched
 * when the dialog opens, for that picker. The dialog closes, and a new text
 * channel opens, only once the backend confirms the creation; a typed refusal
 * shows in the feedback slot. A chosen category is a move after the creation:
 * if it fails the channel exists, the failure shows in the feedback slot, Try
 * again repeats only the move and Skip leaves. A new voice channel is not
 * opened: it appears in the list, where one click joins it.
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
  const [state, dispatch] = useReducer(createChannelReducer, CREATE_CHANNEL_START);
  const nameRef = useRef<HTMLInputElement>(null);
  const membersEntry = useScopedSpaceQuery(accountId, scopedMembersKey(spaceId));
  const rolesEntry = useScopedSpaceQuery(accountId, scopedRolesKey(spaceId));
  const channelsEntry = useScopedSpaceQuery(accountId, scopedChannelsKey(spaceId));
  const members = membersEntry?.kind === "members" ? membersEntry.members : [];
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : [];
  const categories = channelsEntry?.kind === "channels" ? channelsEntry.categories : NO_CATEGORIES;
  const loading =
    membersEntry === null ||
    rolesEntry === null ||
    membersEntry.status === "loading" ||
    rolesEntry.status === "loading";

  // Each opening starts empty.
  useEffect(() => {
    if (!open) return;
    dispatch({ kind: "open" });
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId);
    void fetchScopedSpaceRoles(scopedSpaceQueryStore, spaceId);
  }, [open, spaceId]);

  /** Ends the dialog; a new text channel opens. */
  function finish(channelId: string) {
    onClose();
    if (state.channelType === "text") {
      void navigate(buildSpaceChannelRoute(spaceId, channelId), {
        state: productLocationState(accountId),
      });
    }
  }

  return (
    <ScopedCreateChannelDialogView
      open={open}
      state={state}
      categories={categories}
      members={members}
      roles={roles}
      loading={loading}
      nameRef={nameRef}
      dirty={
        state.createdChannelId === null &&
        (state.name.length > 0 ||
          state.channelType !== "text" ||
          state.categoryId !== null ||
          state.isPrivate)
      }
      onNameChange={(value) => dispatch({ kind: "name", value })}
      onChannelTypeChange={(value) => dispatch({ kind: "type", value })}
      onCategoryChange={(value) => dispatch({ kind: "category", value })}
      onPrivateChange={(value) => dispatch({ kind: "private", value })}
      onToggle={(grantee, checked) => dispatch({ kind: "grantee", grantee, checked })}
      onClose={() =>
        state.createdChannelId === null ? onClose() : finish(state.createdChannelId)
      }
      onSubmit={async () => {
        const attempt = await attemptCreateChannel(
          { ...state, categoryId: listedCategoryId(categories, state.categoryId) },
          spaceId,
          messages,
        );
        switch (attempt.kind) {
          case "nameError":
            dispatch({ kind: "nameError", message: attempt.message });
            nameRef.current?.focus();
            return undefined;
          case "failed":
            return { ok: false, message: attempt.message };
          case "created":
            dispatch({ kind: "created", channelId: attempt.channelId });
            if (attempt.categoryError === null) {
              finish(attempt.channelId);
              return { ok: true };
            }
            return { ok: false, message: attempt.categoryError };
        }
      }}
    />
  );
}

/**
 * The create-channel dialog as `state` shows it, presentational (the dialog
 * holds the state). Once the channel exists only the category can still
 * change; the button turns into Try again, and Cancel into Skip.
 */
export function ScopedCreateChannelDialogView({
  open,
  state,
  categories,
  members,
  roles,
  loading,
  nameRef,
  dirty,
  onNameChange,
  onChannelTypeChange,
  onCategoryChange,
  onPrivateChange,
  onToggle,
  onSubmit,
  onClose,
  portal,
}: {
  open: boolean;
  state: CreateChannelState;
  categories: readonly ScopedCategorySummary[];
  members: readonly ScopedSpaceMember[];
  roles: readonly ScopedRoleSummary[];
  loading: boolean;
  nameRef?: RefObject<HTMLInputElement | null>;
  dirty: boolean;
  onNameChange(name: string): void;
  onChannelTypeChange(type: ScopedChannelType): void;
  onCategoryChange(categoryId: string | null): void;
  onPrivateChange(isPrivate: boolean): void;
  onToggle(grantee: ScopedChannelGrantee, checked: boolean): void;
  onSubmit(): Promise<FormSubmitResult>;
  onClose(): void;
  /** `false`: a static specimen (markup tests), rendered in place, not modal. */
  portal?: boolean;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const form = messages.createForms;
  const created = state.createdChannelId !== null;
  return (
    <HubFormDialog
      open={open}
      onClose={onClose}
      title={text.createChannelDialogTitle}
      size="md"
      initialFocus={nameRef}
      dirty={dirty}
      submitLabel={created ? form.tryAgain : text.create}
      cancelLabel={created ? form.skip : undefined}
      feedback={null}
      onSubmit={onSubmit}
      portal={portal}
    >
      <ScopedCreateChannelFields
        state={state}
        categories={categories}
        members={members}
        roles={roles}
        loading={loading}
        nameRef={nameRef}
        onNameChange={onNameChange}
        onChannelTypeChange={onChannelTypeChange}
        onCategoryChange={onCategoryChange}
        onPrivateChange={onPrivateChange}
        onToggle={onToggle}
      />
    </HubFormDialog>
  );
}

/**
 * The create-channel form's fields, presentational: the channel type as
 * choice cards, the name, the category (only while the Space has any) and the
 * private switch with its picker. Everything but the category is locked once
 * the channel exists.
 */
export function ScopedCreateChannelFields({
  state,
  categories,
  members,
  roles,
  loading,
  nameRef,
  onNameChange,
  onChannelTypeChange,
  onCategoryChange,
  onPrivateChange,
  onToggle,
}: {
  state: CreateChannelState;
  categories: readonly ScopedCategorySummary[];
  members: readonly ScopedSpaceMember[];
  roles: readonly ScopedRoleSummary[];
  loading: boolean;
  nameRef?: RefObject<HTMLInputElement | null>;
  onNameChange(name: string): void;
  onChannelTypeChange(type: ScopedChannelType): void;
  onCategoryChange(categoryId: string | null): void;
  onPrivateChange(isPrivate: boolean): void;
  onToggle(grantee: ScopedChannelGrantee, checked: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const locked = state.createdChannelId !== null;
  return (
    <div data-scope="create-form" data-part="fields">
      <HubChoiceCards
        variant="compact"
        legend={text.channelTypeLegend}
        value={state.channelType}
        debounceMs={0}
        disabled={locked}
        onValueChange={(value) => {
          const next = SCOPED_CHANNEL_TYPES.find((candidate) => candidate === value);
          if (next !== undefined) onChannelTypeChange(next);
        }}
        options={SCOPED_CHANNEL_TYPES.map((candidate) => ({
          value: candidate,
          label: text.channelTypeLabel(candidate),
          description: text.channelTypeDescription(candidate),
          preview:
            candidate === "text" ? (
              <Hash aria-hidden="true" size={20} />
            ) : (
              <Volume2 aria-hidden="true" size={20} />
            ),
        }))}
      />
      <HubField label={text.channelNameLabel} error={state.nameError} messageLines={1} required>
        <HubTextField
          ref={nameRef}
          value={state.name}
          maxLength={CHANNEL_NAME_MAX_BYTES}
          disabled={locked}
          onChange={(event) => onNameChange(event.target.value)}
        />
      </HubField>
      {categories.length > 0 && (
        <HubField label={messages.createForms.categoryLabel} messageLines={1}>
          <ScopedCategorySelect
            categories={categories}
            categoryId={state.categoryId}
            onChange={onCategoryChange}
          />
        </HubField>
      )}
      <ScopedChannelAccessFields
        isPrivate={state.isPrivate}
        chosen={state.chosen}
        members={members}
        roles={roles}
        loading={loading}
        disabled={locked}
        onPrivateChange={onPrivateChange}
        onToggle={onToggle}
      />
    </div>
  );
}

/**
 * The category select, as a `HubField`'s control: No category, then the
 * Space's categories by name. The select names itself; the field lends it its
 * id and its description.
 */
function ScopedCategorySelect({
  id,
  "aria-describedby": describedBy,
  categories,
  categoryId,
  onChange,
}: Pick<HubFieldControlProps, "id" | "aria-describedby"> & {
  categories: readonly ScopedCategorySummary[];
  categoryId: string | null;
  onChange(categoryId: string | null): void;
}) {
  const { messages } = useI18n();
  const form = messages.createForms;
  return (
    <HubSelect
      id={id}
      describedBy={describedBy}
      label={form.categoryLabel}
      labelVisibility="hidden"
      value={categoryId ?? NO_CATEGORY}
      placeholder={form.categoryNone}
      width="match"
      onValueChange={(value) => onChange(value === NO_CATEGORY ? null : value)}
      options={[
        { value: NO_CATEGORY, label: form.categoryNone },
        ...categories.map((category) => ({
          value: category.categoryId,
          label: category.name,
          labelNode: <span lang={userTextLang(category.name)}>{category.name}</span>,
        })),
      ]}
    />
  );
}
