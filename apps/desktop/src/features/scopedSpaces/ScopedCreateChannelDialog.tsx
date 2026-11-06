import { Hash, Megaphone, Volume2 } from "lucide-react";
import { useEffect, useReducer, useRef, type RefObject } from "react";
import { useNavigate } from "react-router";

import { buildSpaceChannelRoute, productLocationState } from "../../app/router/routeDescriptors";
import type { ScopedChannelGrantee } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedCategorySummary, ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { toast } from "../../shared/ui/overlay/toast";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog, type FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { HubSelect } from "../../shared/ui/overlay/HubSelect";
import { HubChoiceCards } from "../../shared/ui/primitive/HubChoiceCards";
import { HubField, type HubFieldControlProps } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import { ScopedChannelAccessFields } from "./ScopedChannelAccessFields";
import { ScopedIconField } from "./ScopedIconField";
import {
  attemptCreateChannel,
  CHANNEL_NAME_MAX_BYTES,
  CREATE_CHANNEL_START,
  createChannelReducer,
  listedCategoryId,
  SCOPED_CHANNEL_KINDS,
  type CreateChannelState,
  type ScopedChannelKind,
} from "./scopedCreateChannelFlow";
import { fetchScopedSpaceMembers, fetchScopedSpaceRoles } from "./scopedSpaceQueries";
import { scopedSpaceCapabilities } from "./scopedSpaceCapabilities";
import {
  SCOPED_SPACE_LIST_KEY,
  scopedChannelsKey,
  scopedMembersKey,
  scopedRolesKey,
} from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";

const NO_CATEGORIES: readonly ScopedCategorySummary[] = [];
/** The category select's value for "no category"; a category's own value is its 64-character id. */
const NO_CATEGORY = "none";

/**
 * Create channel (design-system 10.7, md; plan slice F): the channel kind as
 * choice cards (Text, "Messages and files"; Voice, "Talk live"; Announcement,
 * "Everyone reads, chosen people write"), chosen for good; the name; an
 * optional icon shown before the name (test round 1, T19); the category, as a
 * select, once the Space has categories; and, for a text or voice channel, a
 * private switch that opens the picker of who reads and writes it -- for an
 * announcement channel the picker of who writes it, always shown
 * (`ScopedChannelAccessFields`). The Space's members and roles are fetched
 * when the dialog opens, for that picker. The dialog closes, and a new text
 * or announcement channel opens, only once the backend confirms the creation;
 * a typed refusal shows in the feedback slot. A chosen category is a move
 * after the creation: if it fails the channel exists, the failure shows in the
 * feedback slot, Try again repeats only the move and Skip leaves. A new voice
 * channel is not opened: it appears in the list, where one click joins it.
 */
export function ScopedCreateChannelDialog({
  accountId,
  spaceId,
  open,
  initialCategoryId = null,
  onClose,
}: {
  accountId: string;
  spaceId: string;
  open: boolean;
  /** The category the form starts in, when it was opened from a category's "+" (test round 1, T29b). */
  initialCategoryId?: string | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const [state, dispatch] = useReducer(createChannelReducer, CREATE_CHANNEL_START);
  const nameRef = useRef<HTMLInputElement>(null);
  const membersEntry = useScopedSpaceQuery(accountId, scopedMembersKey(spaceId));
  const rolesEntry = useScopedSpaceQuery(accountId, scopedRolesKey(spaceId));
  const channelsEntry = useScopedSpaceQuery(accountId, scopedChannelsKey(spaceId));
  // A channel made in a category follows it from the start when its creator may set permissions.
  const listEntry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const canManageRoles = scopedSpaceCapabilities(
    listEntry?.kind === "spaceList" ? (listEntry.spaces.find((space) => space.spaceId === spaceId) ?? null) : null,
  ).manageRoles;
  const members = membersEntry?.kind === "members" ? membersEntry.members : [];
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : [];
  const categories = channelsEntry?.kind === "channels" ? channelsEntry.categories : NO_CATEGORIES;
  const loading =
    membersEntry === null ||
    rolesEntry === null ||
    membersEntry.status === "loading" ||
    rolesEntry.status === "loading";

  // Each opening starts empty, in the category it was opened from.
  useEffect(() => {
    if (!open) return;
    dispatch({ kind: "open", categoryId: initialCategoryId });
    void fetchScopedSpaceMembers(scopedSpaceQueryStore, spaceId);
    void fetchScopedSpaceRoles(scopedSpaceQueryStore, spaceId);
  }, [initialCategoryId, open, spaceId]);

  /** Ends the dialog; a new text or announcement channel opens. */
  function finish(channelId: string) {
    onClose();
    if (state.channelKind !== "voice") {
      void navigate(buildSpaceChannelRoute(spaceId, channelId), {
        state: productLocationState(accountId),
      });
    }
  }

  return (
    <ScopedCreateChannelDialogView
      spaceId={spaceId}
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
          state.channelKind !== "text" ||
          state.icon !== null ||
          state.categoryId !== initialCategoryId ||
          state.isPrivate)
      }
      onNameChange={(value) => dispatch({ kind: "name", value })}
      onChannelTypeChange={(value) => dispatch({ kind: "type", value })}
      onIconChange={(value) => dispatch({ kind: "icon", value })}
      onCategoryChange={(value) => dispatch({ kind: "category", value })}
      categoryNote={!canManageRoles}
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
          canManageRoles,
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
              if (attempt.unsynced) toast.show({ tone: "info", title: messages.createForms.channelNotSyncedToast });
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
  spaceId,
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
  onIconChange,
  onCategoryChange,
  categoryNote = false,
  onPrivateChange,
  onToggle,
  onSubmit,
  onClose,
  portal,
}: {
  spaceId: string;
  open: boolean;
  state: CreateChannelState;
  categories: readonly ScopedCategorySummary[];
  members: readonly ScopedSpaceMember[];
  roles: readonly ScopedRoleSummary[];
  loading: boolean;
  nameRef?: RefObject<HTMLInputElement | null>;
  dirty: boolean;
  onNameChange(name: string): void;
  onChannelTypeChange(kind: ScopedChannelKind): void;
  onIconChange(icon: string | null): void;
  onCategoryChange(categoryId: string | null): void;
  /** The creator may not set permissions: a chosen category's permissions will not reach the new channel yet. */
  categoryNote?: boolean;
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
        spaceId={spaceId}
        state={state}
        categories={categories}
        members={members}
        roles={roles}
        loading={loading}
        nameRef={nameRef}
        onNameChange={onNameChange}
        onChannelTypeChange={onChannelTypeChange}
        onIconChange={onIconChange}
        onCategoryChange={onCategoryChange}
        categoryNote={categoryNote}
        onPrivateChange={onPrivateChange}
        onToggle={onToggle}
      />
    </HubFormDialog>
  );
}

/**
 * The create-channel form's fields, presentational: the channel kind as
 * choice cards, the name, the optional icon, the category (only while the
 * Space has any) and the access fields -- the private switch with its picker,
 * or for an announcement channel who writes it. Everything but the category is
 * locked once the channel exists.
 */
export function ScopedCreateChannelFields({
  spaceId,
  state,
  categories,
  members,
  roles,
  loading,
  nameRef,
  onNameChange,
  onChannelTypeChange,
  onIconChange,
  onCategoryChange,
  categoryNote = false,
  onPrivateChange,
  onToggle,
}: {
  spaceId: string;
  state: CreateChannelState;
  categories: readonly ScopedCategorySummary[];
  members: readonly ScopedSpaceMember[];
  roles: readonly ScopedRoleSummary[];
  loading: boolean;
  nameRef?: RefObject<HTMLInputElement | null>;
  onNameChange(name: string): void;
  onChannelTypeChange(kind: ScopedChannelKind): void;
  onIconChange(icon: string | null): void;
  onCategoryChange(categoryId: string | null): void;
  /** The creator may not set permissions: a chosen category's permissions will not reach the new channel yet. */
  categoryNote?: boolean;
  onPrivateChange(isPrivate: boolean): void;
  onToggle(grantee: ScopedChannelGrantee, checked: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const form = messages.createForms;
  const locked = state.createdChannelId !== null;
  return (
    <div data-scope="create-form" data-part="fields"
      className="hub-has-scope hub-scope-create-form hub-has-part hub-part-fields"
    >
      <div data-scope="create-channel" data-part="kinds"
        className="hub-has-scope hub-scope-create-channel hub-has-part hub-part-kinds"
      >
        <HubChoiceCards
          variant="compact"
          legend={text.channelTypeLegend}
          value={state.channelKind}
          debounceMs={0}
          disabled={locked}
          onValueChange={(value) => {
            const next = SCOPED_CHANNEL_KINDS.find((candidate) => candidate === value);
            if (next !== undefined) onChannelTypeChange(next);
          }}
          options={SCOPED_CHANNEL_KINDS.map((candidate) => ({
            value: candidate,
            label: form.channelKindLabel(candidate),
            description: form.channelKindDescription(candidate),
            preview: <ChannelKindGlyph kind={candidate} />,
          }))}
        />
      </div>
      <HubField label={text.channelNameLabel} error={state.nameError} messageLines={1} required>
        <HubTextField
          ref={nameRef}
          value={state.name}
          maxLength={CHANNEL_NAME_MAX_BYTES}
          disabled={locked}
          onChange={(event) => onNameChange(event.target.value)}
        />
      </HubField>
      <HubField
        label={form.channelIconLabel}
        messageLines={1}
      >
        <ScopedIconField
          value={state.icon}
          onValueChange={onIconChange}
          disabled={locked}
          words={{
            none: form.channelIconNone,
            choose: form.channelIconChoose,
            change: form.channelIconChange,
            remove: form.channelIconRemove,
            missing: form.channelIconMissing,
          }}
        />
      </HubField>
      {categories.length > 0 && (
        <HubField
          label={messages.createForms.categoryLabel}
          description={categoryNote && state.categoryId !== null ? messages.createForms.categoryNotSyncedNote : undefined}
          messageLines={categoryNote && state.categoryId !== null ? 2 : 1}
        >
          <ScopedCategorySelect
            categories={categories}
            categoryId={state.categoryId}
            onChange={onCategoryChange}
          />
        </HubField>
      )}
      <ScopedChannelAccessFields
        spaceId={spaceId}
        isPrivate={state.isPrivate}
        announcement={state.channelKind === "announcement"}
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

/** The glyph on a kind's choice card: the sign the channel's row wears in the list. */
function ChannelKindGlyph({ kind }: { kind: ScopedChannelKind }) {
  switch (kind) {
    case "text":
      return <Hash aria-hidden="true" size={20} />;
    case "voice":
      return <Volume2 aria-hidden="true" size={20} />;
    case "announcement":
      return <Megaphone aria-hidden="true" size={20} />;
  }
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
          labelNode: <span data-user-text="">{category.name}</span>,
        })),
      ]}
    />
  );
}
